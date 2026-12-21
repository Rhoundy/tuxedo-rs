//! One color and brightness for the keyboard backlight (and other LEDs) in all profiles.
//!
//! tailord supports a color profile per LED in each profile. This page manages one
//! color profile per group of LEDs and makes all profiles use it.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::{ActionRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::glib::SignalHandlerId;
use gtk::prelude::{
    BoxExt, DrawingAreaExt, DrawingAreaExtManual, ObjectExt, OrientableExt, RangeExt, ScaleExt,
    WidgetExt,
};
use relm4::{adw, component, gtk, Component, ComponentParts, ComponentSender};
use relm4_icons::icon_names;
use tailor_api::{Color, ColorProfile, LedProfile};

use super::chart::Colors;
use super::illustrations;
use crate::app::FullProfileInfo;
use crate::state::{hardware_capabilities, tailor_connection, TailorStateMsg, STATE};
use crate::{templates, util};

/// Wait for more changes before applying them, for example while a slider is moved.
const APPLY_DELAY: Duration = Duration::from_millis(300);

/// Color and brightness of the keys and the light bar.
type PictureColors = [Option<(Color, f64)>; 2];

/// LEDs of the same device and function, for example all keys of a keyboard.
struct LedGroup {
    device_name: String,
    function: String,
    /// Name of the color profile that is used by all profiles.
    profile_name: String,
    /// The color at full brightness.
    color: Color,
    /// In percent
    brightness: f64,
    /// Changed since the colors were sent to tailord the last time.
    changed: bool,
    color_button: gtk::ColorDialogButton,
    color_handler: SignalHandlerId,
    scale: gtk::Scale,
    scale_handler: SignalHandlerId,
}

pub struct Keyboard {
    /// The rows are created once the LEDs are known.
    created: bool,
    groups: Vec<LedGroup>,
    /// Shows the colors of the keyboard and the light bar.
    picture: gtk::DrawingArea,
    /// Color and brightness of the keys and the light bar for the picture.
    picture_colors: Rc<RefCell<PictureColors>>,
    profiles: Vec<FullProfileInfo>,
    active_profile: String,
    /// Increased on every change, to apply only the last one.
    generation: u64,
}

#[derive(Debug)]
pub enum KeyboardInput {
    StateChanged {
        profiles: Vec<FullProfileInfo>,
        active_profile: String,
    },
    SetColor(usize, Color),
    SetBrightness(usize, f64),
}

#[derive(Debug)]
pub enum KeyboardCommand {
    Loaded(usize, ColorProfile),
    Apply(u64),
}

#[component(pub)]
impl Component for Keyboard {
    type CommandOutput = KeyboardCommand;
    type Init = ();
    type Input = KeyboardInput;
    type Output = ();

    view! {
        #[template]
        templates::CustomClamp {
            #[template_child]
            clamp {
                #[local_ref]
                container -> gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 24,
                    set_margin_start: 12,
                    set_margin_end: 12,
                }
            }
        }
    }

    fn init(
        _: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        STATE.subscribe(sender.input_sender(), |state| {
            let state = state.unwrap();
            KeyboardInput::StateChanged {
                profiles: state.profiles.clone(),
                active_profile: state.active_profile_name.clone(),
            }
        });

        let container = gtk::Box::default();
        let model = Self {
            created: false,
            groups: Vec::new(),
            picture: gtk::DrawingArea::new(),
            picture_colors: Rc::new(RefCell::new([None, None])),
            profiles: Vec::new(),
            active_profile: String::new(),
            generation: 0,
        };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        input: Self::Input,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match input {
            KeyboardInput::StateChanged {
                profiles,
                active_profile,
            } => {
                self.profiles = profiles;
                self.active_profile = active_profile;
                // The LEDs are only known after connecting to tailord.
                if !self.created {
                    self.created = true;
                    self.create_groups(&widgets.container, &sender);
                }
            }
            KeyboardInput::SetColor(idx, color) => {
                if let Some(group) = self.groups.get_mut(idx) {
                    group.color = color;
                    group.changed = true;
                    self.schedule_apply(&sender);
                }
            }
            KeyboardInput::SetBrightness(idx, brightness) => {
                if let Some(group) = self.groups.get_mut(idx) {
                    group.brightness = brightness;
                    group.changed = true;
                    self.schedule_apply(&sender);
                }
            }
        }
        self.update_picture();
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        _sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        self.handle_command(message);
        self.update_picture();
    }
}

impl Keyboard {
    fn handle_command(&mut self, message: KeyboardCommand) {
        match message {
            KeyboardCommand::Loaded(idx, profile) => {
                if let Some(group) = self.groups.get_mut(idx) {
                    let (color, brightness) = split_brightness(&profile);
                    group.color = color;
                    group.brightness = brightness;
                    // Show the values without applying them again.
                    group.color_button.block_signal(&group.color_handler);
                    group
                        .color_button
                        .set_rgba(&util::color_to_rgba(group.color.clone()));
                    group.color_button.unblock_signal(&group.color_handler);
                    group.scale.block_signal(&group.scale_handler);
                    group.scale.set_value(brightness);
                    group.scale.unblock_signal(&group.scale_handler);
                }
            }
            KeyboardCommand::Apply(generation) => {
                if generation == self.generation {
                    self.apply();
                }
            }
        }
    }

    fn update_picture(&self) {
        let color = |function: &str| {
            self.groups
                .iter()
                .find(|group| group.function == function)
                .map(|group| (group.color.clone(), group.brightness))
        };
        *self.picture_colors.borrow_mut() = [color("kbd_backlight"), color("lightbar")];
        self.picture.queue_draw();
    }

    fn create_groups(&mut self, container: &gtk::Box, sender: &ComponentSender<Self>) {
        let Some(capabilities) = hardware_capabilities() else {
            return;
        };
        let active = self
            .profiles
            .iter()
            .find(|profile| profile.name == self.active_profile);

        let mut keys: Vec<(String, String)> = Vec::new();
        for device in &capabilities.led_devices {
            let key = (
                device.device_name.clone(),
                function_group(&device.function).to_owned(),
            );
            if !keys.contains(&key) {
                keys.push(key);
            }
        }

        if !keys.is_empty() {
            let colors = Rc::new(Colors::new());
            let picture_colors = self.picture_colors.clone();
            self.picture.set_content_height(190);
            self.picture.set_draw_func(move |_, ctx, width, height| {
                let picture = picture_colors.borrow();
                illustrations::draw_keyboard(
                    ctx,
                    width as f64,
                    height as f64,
                    picture[0]
                        .as_ref()
                        .map(|(color, brightness)| (color, *brightness)),
                    picture[1]
                        .as_ref()
                        .map(|(color, brightness)| (color, *brightness)),
                    &colors,
                );
            });
            self.picture.set_margin_top(6);
            self.picture.set_margin_bottom(6);
            container.append(&self.picture);
        }

        for (idx, (device_name, function)) in keys.into_iter().enumerate() {
            let (title, icon) = match function.as_str() {
                "kbd_backlight" => (
                    "Keyboard backlight".to_owned(),
                    icon_names::KEYBOARD_REGULAR,
                ),
                "lightbar" => ("Light bar".to_owned(), icon_names::LIGHTBULB_REGULAR),
                function => (function.to_owned(), icon_names::COLOR),
            };
            let profile_name = match function.as_str() {
                "kbd_backlight" => "keyboard".to_owned(),
                function => function.to_owned(),
            };

            let color_button = gtk::ColorDialogButton::new(Some(
                gtk::ColorDialog::builder().with_alpha(false).build(),
            ));
            color_button.set_valign(gtk::Align::Center);
            // Until the color of the active profile is loaded.
            color_button.set_rgba(&util::color_to_rgba(white()));
            let color_handler = {
                let sender = sender.clone();
                color_button.connect_rgba_notify(move |button| {
                    sender.input(KeyboardInput::SetColor(
                        idx,
                        util::rgba_to_color(button.rgba()),
                    ));
                })
            };

            let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
            scale.set_round_digits(0);
            scale.set_draw_value(true);
            scale.set_value_pos(gtk::PositionType::Left);
            scale.set_width_request(200);
            scale.set_valign(gtk::Align::Center);
            scale.set_format_value_func(|_, value| format!("{value:.0} %"));
            scale.set_value(100.0);
            let scale_handler = {
                let sender = sender.clone();
                scale.connect_value_changed(move |scale| {
                    sender.input(KeyboardInput::SetBrightness(idx, scale.value()));
                })
            };

            let group = adw::PreferencesGroup::new();
            group.set_title(&title);
            group.set_description(Some("Used by all profiles"));

            let color_row = adw::ActionRow::new();
            color_row.set_title("Color");
            color_row.add_prefix(&gtk::Image::from_icon_name(icon));
            color_row.add_suffix(&color_button);
            group.add(&color_row);

            let brightness_row = adw::ActionRow::new();
            brightness_row.set_title("Brightness");
            brightness_row.add_prefix(&gtk::Image::from_icon_name(
                icon_names::BRIGHTNESS_HIGH_REGULAR,
            ));
            brightness_row.add_suffix(&scale);
            group.add(&brightness_row);
            container.append(&group);

            // Show the color of the active profile.
            let current = active.and_then(|profile| {
                profile
                    .data
                    .leds
                    .iter()
                    .find(|led| {
                        led.device_name == device_name && function_group(&led.function) == function
                    })
                    .map(|led| led.profile.clone())
            });
            if let (Some(connection), Some(current)) = (tailor_connection(), current) {
                sender.oneshot_command(async move {
                    let profile = connection
                        .get_led_profile(&current)
                        .await
                        .unwrap_or(ColorProfile::None);
                    KeyboardCommand::Loaded(idx, profile)
                });
            }

            self.groups.push(LedGroup {
                device_name,
                function,
                profile_name,
                color: white(),
                brightness: 100.0,
                changed: false,
                color_button,
                color_handler,
                scale,
                scale_handler,
            });
        }

        if self.groups.is_empty() {
            let status = adw::StatusPage::new();
            status.set_icon_name(Some(icon_names::KEYBOARD_REGULAR));
            status.set_title("No keyboard backlight found");
            status.set_description(Some("tailord didn't find any LEDs on this laptop."));
            container.append(&status);
        }
    }

    fn schedule_apply(&mut self, sender: &ComponentSender<Self>) {
        self.generation += 1;
        let generation = self.generation;
        sender.oneshot_command(async move {
            tokio::time::sleep(APPLY_DELAY).await;
            KeyboardCommand::Apply(generation)
        });
    }

    /// Save the color profiles and make all profiles use them.
    fn apply(&mut self) {
        let (Some(connection), Some(capabilities)) = (tailor_connection(), hardware_capabilities())
        else {
            return;
        };

        // The color profile each LED should use.
        let leds: Vec<LedProfile> = capabilities
            .led_devices
            .iter()
            .filter_map(|device| {
                let group = self.groups.iter().find(|group| {
                    group.device_name == device.device_name
                        && group.function == function_group(&device.function)
                })?;
                Some(LedProfile {
                    device_name: device.device_name.clone(),
                    function: device.function.clone(),
                    profile: group.profile_name.clone(),
                    mode: device.mode,
                })
            })
            .collect();
        let names: Vec<String> = self
            .profiles
            .iter()
            .map(|profile| profile.name.clone())
            .collect();

        let color_profiles: Vec<(String, ColorProfile, bool)> = self
            .groups
            .iter()
            .map(|group| {
                let scale = group.brightness / 100.0;
                let channel = |value: u8| (value as f64 * scale).round() as u8;
                let color = Color {
                    r: channel(group.color.r),
                    g: channel(group.color.g),
                    b: channel(group.color.b),
                };
                let profile = ColorProfile::Single(color);
                (group.profile_name.clone(), profile, group.changed)
            })
            .collect();
        for group in &mut self.groups {
            group.changed = false;
        }

        let active_profile = self.active_profile.clone();
        // In this order, so the color profiles exist before the profiles use them.
        relm4::spawn(async move {
            // Change the profiles as tailord has them, not the copies of the GUI, which
            // might be outdated. A profile that can't be read is left unchanged.
            let mut changed_profiles = Vec::new();
            for name in names {
                let mut data = match connection.get_global_profile(&name).await {
                    Ok(data) => data,
                    Err(err) => {
                        STATE.emit(TailorStateMsg::Error(format!(
                            "Failed to read the profile \"{name}\": {err}"
                        )));
                        continue;
                    }
                };
                let mut changed = false;
                for new_led in &leds {
                    match data.leds.iter_mut().find(|led| {
                        led.device_name == new_led.device_name && led.function == new_led.function
                    }) {
                        Some(led) if led.profile == new_led.profile => {}
                        Some(led) => {
                            new_led.profile.clone_into(&mut led.profile);
                            changed = true;
                        }
                        None => {
                            data.leds.push(new_led.clone());
                            changed = true;
                        }
                    }
                }
                if changed {
                    changed_profiles.push(FullProfileInfo { name, data });
                }
            }

            // Updating a keyboard with one LED per key takes a while, so only send the changed
            // colors. All of them when the profiles start using them, so that none is missing.
            let all_colors = !changed_profiles.is_empty();
            for (name, profile, changed) in color_profiles {
                if !(all_colors || changed) {
                    continue;
                }
                if let Err(err) = connection.add_led_profile(&name, &profile).await {
                    STATE.emit(TailorStateMsg::Error(err.to_string()));
                    return;
                }
            }
            let mut reload = false;
            for profile in &changed_profiles {
                if let Err(err) = connection
                    .add_global_profile(&profile.name, &profile.data)
                    .await
                {
                    STATE.emit(TailorStateMsg::Error(err.to_string()));
                    return;
                }
                reload |= profile.name == active_profile;
            }
            if reload {
                if let Err(err) = connection.reload().await {
                    STATE.emit(TailorStateMsg::Error(err.to_string()));
                }
            }
            for profile in changed_profiles {
                STATE.emit(TailorStateMsg::ProfileChanged(profile));
            }
        });
    }
}

/// LEDs whose functions only differ in a number, like `kbd_backlight`, `kbd_backlight_1`,
/// `kbd_backlight_2`, ... belong together.
pub fn function_group(function: &str) -> &str {
    match function.rsplit_once('_') {
        Some((base, number)) if number.chars().all(|c| c.is_ascii_digit()) => base,
        _ => function,
    }
}

/// Split a color into the color at full brightness and the brightness in percent.
fn split_brightness(profile: &ColorProfile) -> (Color, f64) {
    let color = match profile {
        ColorProfile::Single(color) => color.clone(),
        ColorProfile::Multiple(points) => match points.first() {
            Some(point) => point.color.clone(),
            None => return (white(), 0.0),
        },
        ColorProfile::None => return (white(), 0.0),
    };
    let max = color.r.max(color.g).max(color.b);
    if max == 0 {
        return (white(), 0.0);
    }
    let scale = 255.0 / max as f64;
    let channel = |value: u8| (value as f64 * scale).round().min(255.0) as u8;
    (
        Color {
            r: channel(color.r),
            g: channel(color.g),
            b: channel(color.b),
        },
        max as f64 * 100.0 / 255.0,
    )
}

fn white() -> Color {
    Color {
        r: 255,
        g: 255,
        b: 255,
    }
}
