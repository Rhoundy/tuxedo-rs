use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::PreferencesGroupExt;
use gtk::gdk::RGBA;
use gtk::prelude::{
    BoxExt, ButtonExt, DrawingAreaExt, DrawingAreaExtManual, OrientableExt, WidgetExt,
};
use relm4::{adw, component, gtk, Component, ComponentParts, ComponentSender};
use relm4_icons::icon_names;
use tailor_api::{
    AquarisInfo, AquarisLed, AquarisLedMode, AquarisSettings, AquarisState, Color, PumpVoltage,
};

use tailor_client::ClientError;

use super::chart::Colors;
use super::illustrations;
use crate::state::{tailor_connection, TailorStateMsg, STATE};
use crate::{templates, util};

const REFRESH_INTERVAL: Duration = Duration::from_secs(3);

const PUMP_OPTIONS: [&str; 3] = ["Off", "7 V", "8 V"];
const PUMP_VOLTAGES: [Option<PumpVoltage>; 3] =
    [None, Some(PumpVoltage::V7), Some(PumpVoltage::V8)];

const LED_OPTIONS: [&str; 5] = ["Off", "Static", "Breathe", "Colorful", "Breathe colorful"];
const LED_MODES: [Option<AquarisLedMode>; 5] = [
    None,
    Some(AquarisLedMode::Static),
    Some(AquarisLedMode::Breathe),
    Some(AquarisLedMode::Colorful),
    Some(AquarisLedMode::BreatheColor),
];

pub struct Aquaris {
    /// `None` until tailord reported the state, or if the Aquaris isn't supported.
    state: Option<AquarisState>,
    settings: AquarisSettings,
    /// Connecting (`true`) or disconnecting (`false`).
    pending: Option<bool>,
    picture: gtk::DrawingArea,
    /// Connected, pump on and LED color, for the picture.
    picture_state: Rc<RefCell<(bool, bool, Option<RGBA>)>>,
    /// Values that are restored when the fan or the LEDs are turned on again.
    fan_speed: u8,
    led_color: Color,
}

#[derive(Debug)]
pub enum AquarisInput {
    ToggleConnection,
    SetFanOn(bool),
    SetFanSpeed(u8),
    SetPump(usize),
    SetLedMode(usize),
    SetLedColor(Color),
}

#[derive(Debug)]
pub enum AquarisCommand {
    Info(Option<AquarisInfo>),
    ConnectionChanged(Result<(), String>),
}

#[component(pub)]
impl Component for Aquaris {
    type CommandOutput = AquarisCommand;
    type Init = ();
    type Input = AquarisInput;
    type Output = ();

    view! {
        #[template]
        templates::CustomClamp {
            #[template_child]
            clamp {
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 24,

                    #[local_ref]
                    picture -> gtk::DrawingArea {
                        set_hexpand: true,
                        set_content_height: 190,
                        set_margin_top: 6,
                    },

                    adw::PreferencesGroup {
                        set_title: "Connection",
                        set_description: Some("Plug in the water tubes before connecting, the pump starts right away"),

                        #[template]
                        add = &templates::ProfileListItem {
                            #[template_child]
                            image -> gtk::Image {
                                set_icon_name: Some(icon_names::BLUETOOTH),
                            },
                            #[template_child]
                            label -> gtk::Label {
                                #[watch]
                                set_label: model.state_label(),
                            },
                            #[template_child]
                            row -> gtk::Box {
                                set_spacing: 12,

                                gtk::Spinner {
                                    #[watch]
                                    set_spinning: model.pending.is_some(),
                                },
                                gtk::Button {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_label: if model.state == Some(AquarisState::Disconnected) {
                                        "Connect"
                                    } else {
                                        "Disconnect"
                                    },
                                    #[watch]
                                    set_sensitive: model.state.is_some() && model.pending.is_none(),
                                    connect_clicked => AquarisInput::ToggleConnection,
                                },
                            }
                        },
                    },

                    adw::PreferencesGroup {
                        set_title: "Settings",
                        #[watch]
                        set_sensitive: model.state.is_some(),

                        #[template]
                        add = &templates::ProfileListItem {
                            #[template_child]
                            image -> gtk::Image {
                                set_icon_name: Some(icon_names::DATA_BAR_VERTICAL_ASCENDING_FILLED),
                            },
                            #[template_child]
                            label -> gtk::Label {
                                set_label: "Fan speed (%)",
                            },
                            #[template_child]
                            row -> gtk::Box {
                                set_spacing: 12,

                                gtk::SpinButton::with_range(0.0, 100.0, 5.0) {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_sensitive: model.settings.fan_speed.is_some(),
                                    #[watch]
                                    #[block_signal(fan_speed_handler)]
                                    set_value: model.fan_speed as f64,
                                    connect_value_changed[sender] => move |button| {
                                        sender.input(AquarisInput::SetFanSpeed(button.value() as u8));
                                    } @fan_speed_handler,
                                },
                                gtk::Switch {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    #[block_signal(fan_on_handler)]
                                    set_active: model.settings.fan_speed.is_some(),
                                    connect_active_notify[sender] => move |switch| {
                                        sender.input(AquarisInput::SetFanOn(switch.is_active()));
                                    } @fan_on_handler,
                                },
                            }
                        },

                        #[template]
                        add = &templates::ProfileListItem {
                            #[template_child]
                            image -> gtk::Image {
                                set_icon_name: Some(icon_names::WATER_REGULAR),
                            },
                            #[template_child]
                            label -> gtk::Label {
                                set_label: "Pump",
                            },
                            #[template_child]
                            row -> gtk::Box {
                                gtk::DropDown::from_strings(&PUMP_OPTIONS) {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    #[block_signal(pump_handler)]
                                    set_selected: index_of(&PUMP_VOLTAGES, &model.settings.pump),
                                    connect_selected_notify[sender] => move |drop_down| {
                                        sender.input(AquarisInput::SetPump(drop_down.selected() as usize));
                                    } @pump_handler,
                                },
                            }
                        },

                        #[template]
                        add = &templates::ProfileListItem {
                            #[template_child]
                            image -> gtk::Image {
                                set_icon_name: Some(icon_names::COLOR),
                            },
                            #[template_child]
                            label -> gtk::Label {
                                set_label: "LEDs",
                            },
                            #[template_child]
                            row -> gtk::Box {
                                set_spacing: 12,

                                gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build())) {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    set_sensitive: model.uses_led_color(),
                                    #[watch]
                                    #[block_signal(led_color_handler)]
                                    set_rgba: &util::color_to_rgba(model.led_color.clone()),
                                    connect_rgba_notify[sender] => move |button| {
                                        sender.input(AquarisInput::SetLedColor(util::rgba_to_color(button.rgba())));
                                    } @led_color_handler,
                                },
                                gtk::DropDown::from_strings(&LED_OPTIONS) {
                                    set_valign: gtk::Align::Center,
                                    #[watch]
                                    #[block_signal(led_mode_handler)]
                                    set_selected: index_of(&LED_MODES, &model.settings.led.as_ref().map(|led| led.mode)),
                                    connect_selected_notify[sender] => move |drop_down| {
                                        sender.input(AquarisInput::SetLedMode(drop_down.selected() as usize));
                                    } @led_mode_handler,
                                },
                            }
                        },
                    },
                }
            }
        }
    }

    fn init(
        _: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let settings = AquarisSettings::default();
        let picture = gtk::DrawingArea::new();
        let picture_state = Rc::new(RefCell::new((false, false, None)));
        {
            let picture_state = picture_state.clone();
            let colors = Colors::new();
            picture.set_draw_func(move |_, ctx, width, height| {
                let (connected, pump_on, led) = *picture_state.borrow();
                illustrations::draw_aquaris(
                    ctx,
                    width as f64,
                    height as f64,
                    connected,
                    pump_on,
                    led,
                    &colors,
                );
            });
        }
        let model = Self {
            state: None,
            fan_speed: settings.fan_speed.unwrap_or_default(),
            led_color: settings.led.as_ref().map(|led| led.color.clone()).unwrap(),
            settings,
            pending: None,
            picture: picture.clone(),
            picture_state,
        };

        // There are no notifications, for example if the connection was lost.
        sender.command(|out, shutdown| {
            shutdown
                .register(async move {
                    loop {
                        if let Some(connection) = tailor_connection() {
                            let info = connection.get_aquaris_info().await.ok();
                            if out.send(AquarisCommand::Info(info)).is_err() {
                                break;
                            }
                        }
                        tokio::time::sleep(REFRESH_INTERVAL).await;
                    }
                })
                .drop_on_shutdown()
        });

        let widgets = view_output!();

        ComponentParts { model, widgets }
    }

    fn update(&mut self, input: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        match input {
            AquarisInput::ToggleConnection => {
                let Some(connection) = tailor_connection() else {
                    return;
                };
                let connect = self.state == Some(AquarisState::Disconnected);
                self.pending = Some(connect);
                sender.oneshot_command(async move {
                    let result = if connect {
                        connection.connect_aquaris().await
                    } else {
                        connection.disconnect_aquaris().await
                    };
                    AquarisCommand::ConnectionChanged(result.map_err(error_message))
                });
                return;
            }
            AquarisInput::SetFanOn(on) => {
                self.settings.fan_speed = on.then_some(self.fan_speed);
            }
            AquarisInput::SetFanSpeed(speed) => {
                self.fan_speed = speed;
                self.settings.fan_speed = Some(speed);
            }
            AquarisInput::SetPump(idx) => {
                self.settings.pump = PUMP_VOLTAGES.get(idx).copied().flatten();
            }
            AquarisInput::SetLedMode(idx) => {
                self.settings.led = LED_MODES
                    .get(idx)
                    .copied()
                    .flatten()
                    .map(|mode| AquarisLed {
                        color: self.led_color.clone(),
                        mode,
                    });
            }
            AquarisInput::SetLedColor(color) => {
                self.led_color = color.clone();
                if let Some(led) = &mut self.settings.led {
                    led.color = color;
                }
            }
        }

        if let Some(connection) = tailor_connection() {
            let settings = self.settings.clone();
            relm4::spawn(async move {
                if let Err(err) = connection.set_aquaris_settings(&settings).await {
                    STATE.emit(TailorStateMsg::Error(error_message(err)));
                }
            });
        }
        self.update_picture();
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            AquarisCommand::Info(info) => {
                let Some(AquarisInfo { state, settings }) = info else {
                    self.state = None;
                    self.update_picture();
                    return;
                };
                // Load the settings once. Later, the settings of this page are newer.
                if self.state.is_none() {
                    if let Some(speed) = settings.fan_speed {
                        self.fan_speed = speed;
                    }
                    if let Some(led) = &settings.led {
                        self.led_color = led.color.clone();
                    }
                    self.settings = settings;
                }
                self.state = Some(state);
            }
            AquarisCommand::ConnectionChanged(result) => {
                self.pending = None;
                if let Err(err) = result {
                    STATE.emit(TailorStateMsg::Error(err));
                }
                if let Some(connection) = tailor_connection() {
                    sender.oneshot_command(async move {
                        AquarisCommand::Info(connection.get_aquaris_info().await.ok())
                    });
                }
            }
        }
        self.update_picture();
    }
}

impl Aquaris {
    fn update_picture(&self) {
        let led = self.settings.led.as_ref().map(|led| match led.mode {
            // The colorful effects ignore the color.
            AquarisLedMode::Colorful | AquarisLedMode::BreatheColor => {
                illustrations::rgb(illustrations::PURPLE)
            }
            _ => illustrations::color_rgba(&led.color, 1.0),
        });
        *self.picture_state.borrow_mut() = (
            self.state == Some(AquarisState::Connected),
            self.settings.pump.is_some(),
            led,
        );
        self.picture.queue_draw();
    }

    fn state_label(&self) -> &'static str {
        match (self.pending, self.state) {
            (Some(true), _) | (None, Some(AquarisState::Connecting)) => "Connecting…",
            (Some(false), _) => "Disconnecting…",
            (None, Some(AquarisState::Connected)) => "Connected",
            (None, Some(AquarisState::Disconnected)) => "Disconnected",
            (None, None) => "Not available",
        }
    }

    /// The color is ignored by the colorful effects.
    fn uses_led_color(&self) -> bool {
        matches!(
            self.settings.led.as_ref().map(|led| led.mode),
            Some(AquarisLedMode::Static | AquarisLedMode::Breathe)
        )
    }
}

/// The messages of tailord explain the problem, so leave out the name of the D-Bus error.
fn error_message(err: ClientError) -> String {
    match err {
        ClientError::BusError(err) => {
            let message = err.to_string();
            match message.split_once(": ") {
                Some((name, message)) if name.starts_with("org.") => message.to_owned(),
                _ => message,
            }
        }
        err => err.to_string(),
    }
}

fn index_of<T: PartialEq>(options: &[T], value: &T) -> u32 {
    options
        .iter()
        .position(|option| option == value)
        .unwrap_or_default() as u32
}
