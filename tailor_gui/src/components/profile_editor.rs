//! Page to edit the settings of a profile.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::{
    ActionRowExt, ComboRowExt, EntryRowExt, ExpanderRowExt, PreferencesGroupExt,
    PreferencesPageExt, PreferencesRowExt,
};
use gtk::prelude::{
    BoxExt, ButtonExt, DrawingAreaExt, DrawingAreaExtManual, EditableExt, RangeExt, ScaleExt,
    WidgetExt,
};
use relm4::{adw, gtk, Component, ComponentParts, ComponentSender};
use tailor_api::{CpuProfile, CtgpInfo, FanProfilePoint, ProfileInfo};

use super::chart::{self, Colors};
use crate::state::{hardware_capabilities, tailor_connection, TailorStateMsg, STATE};

/// Wait for more changes before saving, for example while a slider is moved.
const SAVE_DELAY: Duration = Duration::from_millis(500);
/// First entry of the drop-down lists for settings that the profile doesn't change.
const UNCHANGED: &str = "Don't change";

pub struct ProfileEditorInit {
    pub name: String,
    pub info: ProfileInfo,
    pub active: bool,
    pub fan_profiles: Vec<String>,
    pub profile_names: Vec<String>,
}

pub struct ProfileEditor {
    name: String,
    info: ProfileInfo,
    active: bool,
    fan_profiles: Vec<String>,
    profile_names: Vec<String>,
    /// Increased on every change, to save only after the last one.
    generation: u64,
    /// A change wasn't saved yet.
    unsaved: bool,
    curves: Rc<RefCell<Vec<Vec<FanProfilePoint>>>>,
    chart: gtk::DrawingArea,
    title: adw::WindowTitle,
    activate_button: gtk::Button,
    delete_button: gtk::Button,
    min_frequency: Option<gtk::Scale>,
    max_frequency: Option<gtk::Scale>,
}

#[derive(Debug)]
pub enum ProfileEditorInput {
    SetActive(bool),
    SetProfileNames(Vec<String>),
    Activate,
    Delete,
    Rename(String),
    SetFanCurve(usize, u32),
    SetTdp(usize, f64),
    /// In MHz
    SetMinFrequency(f64),
    /// In MHz
    SetMaxFrequency(f64),
    SetBoost(u32),
    SetGovernor(u32),
    SetEnergyPreference(u32),
    SetCtgpOffset(f64),
    SetChargingProfile(u32),
}

#[derive(Debug)]
pub enum ProfileEditorOutput {
    Deleted,
    Renamed(String),
}

#[derive(Debug)]
pub enum ProfileEditorCommand {
    Save(u64),
    FanCurve(usize, Vec<FanProfilePoint>),
}

impl Component for ProfileEditor {
    type CommandOutput = ProfileEditorCommand;
    type Init = ProfileEditorInit;
    type Input = ProfileEditorInput;
    type Output = ProfileEditorOutput;
    type Root = adw::ToolbarView;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::ToolbarView::new()
    }

    fn init(
        init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let ProfileEditorInit {
            name,
            mut info,
            active,
            fan_profiles,
            profile_names,
        } = init;
        let capabilities = hardware_capabilities().unwrap();
        let power = &capabilities.power;
        let num_of_fans = capabilities.num_of_fans as usize;
        info.fans.resize(num_of_fans, "default".to_owned());

        // Header
        let header = adw::HeaderBar::new();
        let title = adw::WindowTitle::new(&name, "");
        header.set_title_widget(Some(&title));
        let activate_button = gtk::Button::with_label("Activate");
        activate_button.add_css_class("suggested-action");
        {
            let sender = sender.clone();
            activate_button.connect_clicked(move |_| sender.input(ProfileEditorInput::Activate));
        }
        header.pack_end(&activate_button);
        root.add_top_bar(&header);

        let page = adw::PreferencesPage::new();
        root.set_content(Some(&page));

        // Fans
        let curves = Rc::new(RefCell::new(vec![Vec::new(); num_of_fans]));
        let chart = gtk::DrawingArea::new();
        if num_of_fans > 0 {
            let colors = Rc::new(Colors::new());
            let curve_colors = [colors.accent, colors.success, colors.warning];

            let group = preferences_group(
                "Fans",
                "Each fan follows its curve for its own temperature, then both fans run at the higher of the two speeds. Change the curves under Fan curves.",
            );
            for (idx, fan) in info.fans.iter().enumerate() {
                let selected = fan_profiles.iter().position(|p| p == fan).unwrap_or(0);
                let row = combo_row(&fan_name(idx, num_of_fans), "", &fan_profiles, selected);
                let sender = sender.clone();
                row.connect_selected_notify(move |row| {
                    sender.input(ProfileEditorInput::SetFanCurve(idx, row.selected()));
                });
                group.add(&row);
            }

            chart.set_content_height(220);
            chart.set_margin_top(12);
            chart.set_margin_start(6);
            chart.set_margin_end(6);
            {
                let curves = curves.clone();
                let colors = colors.clone();
                chart.set_draw_func(move |_, ctx, width, height| {
                    let curves = curves.borrow();
                    let lines: Vec<(&[FanProfilePoint], &gtk::gdk::RGBA)> = curves
                        .iter()
                        .zip(curve_colors.iter().cycle())
                        .map(|(curve, color)| (curve.as_slice(), color))
                        .collect();
                    chart::draw_fan_curves(ctx, width as f64, height as f64, &lines, &colors);
                });
            }

            let legend = gtk::Box::new(gtk::Orientation::Horizontal, 18);
            legend.set_halign(gtk::Align::Center);
            legend.set_margin_bottom(12);
            for (idx, color) in (0..num_of_fans).zip(curve_colors.iter().cycle()) {
                let label = gtk::Label::new(None);
                label.set_markup(&format!(
                    "<span foreground=\"{}\">●</span> {}",
                    color_hex(color),
                    fan_name(idx, num_of_fans)
                ));
                legend.append(&label);
            }

            let chart_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
            chart_box.set_margin_top(12);
            chart_box.append(&chart);
            chart_box.append(&legend);
            group.add(&chart_box);
            page.add(&group);
        }

        // CPU
        let mut min_frequency = None;
        let mut max_frequency = None;
        if !power.tdp.is_empty() || power.cpu.is_some() {
            let group = preferences_group(
                "Processor",
                "Higher limits make the processor faster, but also hotter and louder.",
            );
            for (idx, tdp) in power.tdp.iter().enumerate() {
                let value = info
                    .tdp
                    .as_ref()
                    .and_then(|values| values.get(idx).copied())
                    .unwrap_or(tdp.current);
                let (title, subtitle) = power_limit_label(&tdp.name);
                let (row, scale) = slider_row(
                    &title,
                    subtitle,
                    (tdp.min as f64, tdp.max as f64),
                    value as f64,
                    |value| format!("{value:.0} W"),
                );
                let sender = sender.clone();
                scale.connect_value_changed(move |scale| {
                    sender.input(ProfileEditorInput::SetTdp(idx, scale.value()));
                });
                group.add(&row);
            }

            if let Some(cpu) = &power.cpu {
                let profile = info.cpu.clone().unwrap_or_default();
                let range = (
                    cpu.min_frequency as f64 / 1000.0,
                    cpu.max_frequency as f64 / 1000.0,
                );
                let format = |value: f64| format!("{:.2} GHz", value / 1000.0);

                let value = profile.max_frequency.unwrap_or(cpu.max_frequency) as f64 / 1000.0;
                let (row, scale) = slider_row(
                    "Maximum frequency",
                    "Lower values save power and keep the processor cooler",
                    range,
                    value,
                    format,
                );
                {
                    let sender = sender.clone();
                    scale.connect_value_changed(move |scale| {
                        sender.input(ProfileEditorInput::SetMaxFrequency(scale.value()));
                    });
                }
                group.add(&row);
                max_frequency = Some(scale);

                let value = profile.min_frequency.unwrap_or(cpu.min_frequency) as f64 / 1000.0;
                let (row, scale) = slider_row(
                    "Minimum frequency",
                    "The processor never runs slower than this",
                    range,
                    value,
                    format,
                );
                {
                    let sender = sender.clone();
                    scale.connect_value_changed(move |scale| {
                        sender.input(ProfileEditorInput::SetMinFrequency(scale.value()));
                    });
                }
                group.add(&row);
                min_frequency = Some(scale);

                let boost = match profile.boost {
                    None => 0,
                    Some(true) => 1,
                    Some(false) => 2,
                };
                let row = combo_row(
                    "Boost",
                    "Short bursts above the base frequency",
                    &[UNCHANGED.to_owned(), "On".to_owned(), "Off".to_owned()],
                    boost,
                );
                {
                    let sender = sender.clone();
                    row.connect_selected_notify(move |row| {
                        sender.input(ProfileEditorInput::SetBoost(row.selected()));
                    });
                }
                group.add(&row);

                let advanced = adw::ExpanderRow::new();
                advanced.set_title("Advanced");
                advanced.set_subtitle("Governor and energy preference of the processor");

                let (options, selected) = with_unchanged(
                    &cpu.available_governors,
                    profile.governor.as_deref(),
                    pretty_name,
                );
                let row = combo_row("Governor", "", &options, selected);
                {
                    let sender = sender.clone();
                    row.connect_selected_notify(move |row| {
                        sender.input(ProfileEditorInput::SetGovernor(row.selected()));
                    });
                }
                advanced.add_row(&row);

                if !cpu.available_energy_performance_preferences.is_empty() {
                    let (options, selected) = with_unchanged(
                        &cpu.available_energy_performance_preferences,
                        profile.energy_performance_preference.as_deref(),
                        pretty_name,
                    );
                    let row = combo_row("Energy preference", "", &options, selected);
                    let sender = sender.clone();
                    row.connect_selected_notify(move |row| {
                        sender.input(ProfileEditorInput::SetEnergyPreference(row.selected()));
                    });
                    advanced.add_row(&row);
                }
                group.add(&advanced);
            }
            page.add(&group);
        }

        // GPU
        if let Some(CtgpInfo {
            current,
            max: Some(max),
        }) = &power.ctgp
        {
            let group = preferences_group("Graphics card", "");
            let value = info.ctgp_offset.unwrap_or(*current);
            let (row, scale) = slider_row(
                "Power boost (cTGP)",
                "Extra power for the dedicated graphics card",
                (0.0, *max as f64),
                value as f64,
                |value| format!("+{value:.0} W"),
            );
            let sender = sender.clone();
            scale.connect_value_changed(move |scale| {
                sender.input(ProfileEditorInput::SetCtgpOffset(scale.value()));
            });
            group.add(&row);
            page.add(&group);
        }

        // Battery
        if let Some(charging) = &power.charging {
            let group = preferences_group("Battery", "");
            let (options, selected) = with_unchanged(
                &charging.available,
                info.charging_profile.as_deref(),
                charging_profile_name,
            );
            let row = combo_row(
                "Charging profile",
                "Lower limits protect the battery",
                &options,
                selected,
            );
            let sender = sender.clone();
            row.connect_selected_notify(move |row| {
                sender.input(ProfileEditorInput::SetChargingProfile(row.selected()));
            });
            group.add(&row);
            page.add(&group);
        }

        // Name and deleting
        let group = preferences_group("Profile", "");
        let name_row = adw::EntryRow::new();
        name_row.set_title("Name");
        name_row.set_text(&name);
        name_row.set_show_apply_button(true);
        {
            let sender = sender.clone();
            name_row.connect_apply(move |row| {
                sender.input(ProfileEditorInput::Rename(row.text().to_string()));
            });
        }
        group.add(&name_row);

        let delete_button = gtk::Button::with_label("Delete");
        delete_button.add_css_class("destructive-action");
        delete_button.set_valign(gtk::Align::Center);
        {
            let sender = sender.clone();
            delete_button.connect_clicked(move |_| sender.input(ProfileEditorInput::Delete));
        }
        let delete_row = adw::ActionRow::new();
        delete_row.set_title("Delete this profile");
        delete_row.set_subtitle("The active profile can't be deleted");
        delete_row.add_suffix(&delete_button);
        group.add(&delete_row);
        page.add(&group);

        let mut model = Self {
            name,
            info,
            active,
            fan_profiles,
            profile_names,
            generation: 0,
            unsaved: false,
            curves,
            chart,
            title,
            activate_button,
            delete_button,
            min_frequency,
            max_frequency,
        };
        model.set_active(active);
        for idx in 0..num_of_fans {
            model.load_curve(idx, &sender);
        }

        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, input: Self::Input, sender: ComponentSender<Self>, _root: &Self::Root) {
        let power = &hardware_capabilities().unwrap().power;

        match input {
            ProfileEditorInput::SetActive(active) => {
                self.set_active(active);
                return;
            }
            ProfileEditorInput::SetProfileNames(names) => {
                self.profile_names = names;
                return;
            }
            ProfileEditorInput::Activate => {
                STATE.emit(TailorStateMsg::SetActiveProfile(self.name.clone()));
                return;
            }
            ProfileEditorInput::Delete => {
                // Don't save changes of a deleted profile.
                self.generation += 1;
                self.unsaved = false;
                STATE.emit(TailorStateMsg::DeleteProfile(self.name.clone()));
                sender.output(ProfileEditorOutput::Deleted).ok();
                return;
            }
            ProfileEditorInput::Rename(new_name) => {
                self.rename(new_name.trim(), &sender);
                return;
            }
            ProfileEditorInput::SetFanCurve(idx, selected) => {
                let Some(curve) = self.fan_profiles.get(selected as usize) else {
                    return;
                };
                if let Some(fan) = self.info.fans.get_mut(idx) {
                    fan.clone_from(curve);
                }
                self.load_curve(idx, &sender);
            }
            ProfileEditorInput::SetTdp(idx, value) => {
                let tdp = self
                    .info
                    .tdp
                    .get_or_insert_with(|| power.tdp.iter().map(|tdp| tdp.current).collect());
                if let Some(tdp) = tdp.get_mut(idx) {
                    *tdp = value.round() as i32;
                }
            }
            ProfileEditorInput::SetMinFrequency(value) => {
                let Some(cpu) = &power.cpu else { return };
                self.cpu_profile().min_frequency =
                    frequency(value, cpu.min_frequency, cpu.max_frequency);
                // Keep the range valid.
                if let Some(max) = &self.max_frequency {
                    if max.value() < value {
                        max.set_value(value);
                    }
                }
            }
            ProfileEditorInput::SetMaxFrequency(value) => {
                let Some(cpu) = &power.cpu else { return };
                self.cpu_profile().max_frequency =
                    frequency(value, cpu.min_frequency, cpu.max_frequency);
                if let Some(min) = &self.min_frequency {
                    if min.value() > value {
                        min.set_value(value);
                    }
                }
            }
            ProfileEditorInput::SetBoost(selected) => {
                self.cpu_profile().boost = match selected {
                    1 => Some(true),
                    2 => Some(false),
                    _ => None,
                };
            }
            ProfileEditorInput::SetGovernor(selected) => {
                let Some(cpu) = &power.cpu else { return };
                self.cpu_profile().governor = selected_option(&cpu.available_governors, selected);
            }
            ProfileEditorInput::SetEnergyPreference(selected) => {
                let Some(cpu) = &power.cpu else { return };
                self.cpu_profile().energy_performance_preference =
                    selected_option(&cpu.available_energy_performance_preferences, selected);
            }
            ProfileEditorInput::SetCtgpOffset(value) => {
                self.info.ctgp_offset = Some(value.round() as u8);
            }
            ProfileEditorInput::SetChargingProfile(selected) => {
                let Some(charging) = &power.charging else {
                    return;
                };
                self.info.charging_profile = selected_option(&charging.available, selected);
            }
        }

        self.generation += 1;
        self.unsaved = true;
        let generation = self.generation;
        sender.oneshot_command(async move {
            tokio::time::sleep(SAVE_DELAY).await;
            ProfileEditorCommand::Save(generation)
        });
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        _sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            ProfileEditorCommand::Save(generation) => {
                if generation == self.generation {
                    self.save();
                }
            }
            ProfileEditorCommand::FanCurve(idx, points) => {
                if let Some(curve) = self.curves.borrow_mut().get_mut(idx) {
                    *curve = points;
                }
                self.chart.queue_draw();
            }
        }
    }

    /// The editor is closed, save the changes of the last moment.
    fn shutdown(&mut self, _widgets: &mut Self::Widgets, _output: relm4::Sender<Self::Output>) {
        if self.unsaved {
            self.save();
        }
    }
}

impl ProfileEditor {
    fn save(&mut self) {
        self.unsaved = false;
        STATE.emit(TailorStateMsg::UpdateProfileSettings {
            name: self.name.clone(),
            profile: self.info.clone(),
        });
    }

    fn cpu_profile(&mut self) -> &mut CpuProfile {
        self.info.cpu.get_or_insert_with(CpuProfile::default)
    }

    fn set_active(&mut self, active: bool) {
        self.active = active;
        self.title
            .set_subtitle(if active { "Active profile" } else { "" });
        self.activate_button.set_visible(!active);
        self.delete_button.set_sensitive(!active);
    }

    fn load_curve(&self, idx: usize, sender: &ComponentSender<Self>) {
        let (Some(connection), Some(name)) = (tailor_connection(), self.info.fans.get(idx)) else {
            return;
        };
        let name = name.clone();
        sender.oneshot_command(async move {
            let points = connection.get_fan_profile(&name).await.unwrap_or_default();
            ProfileEditorCommand::FanCurve(idx, points)
        });
    }

    fn rename(&mut self, new_name: &str, sender: &ComponentSender<Self>) {
        let error = if new_name.is_empty() {
            Some("The name can't be empty")
        } else if new_name.contains(['/', '.']) {
            Some("The name can't contain '/' or '.'")
        } else if new_name != self.name && self.profile_names.iter().any(|n| n == new_name) {
            Some("A profile with this name already exists")
        } else {
            None
        };
        if let Some(error) = error {
            STATE.emit(TailorStateMsg::Error(error.to_owned()));
            return;
        }
        if new_name == self.name {
            return;
        }

        STATE.emit(TailorStateMsg::RenameProfile {
            from: self.name.clone(),
            to: new_name.to_owned(),
        });
        new_name.clone_into(&mut self.name);
        self.title.set_title(new_name);
        sender
            .output(ProfileEditorOutput::Renamed(new_name.to_owned()))
            .ok();
    }
}

fn preferences_group(title: &str, description: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.set_title(title);
    if !description.is_empty() {
        group.set_description(Some(description));
    }
    group
}

fn combo_row(title: &str, subtitle: &str, options: &[String], selected: usize) -> adw::ComboRow {
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let row = adw::ComboRow::new();
    row.set_title(title);
    row.set_use_markup(false);
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row.set_model(Some(&gtk::StringList::new(&options)));
    row.set_selected(selected as u32);
    row
}

fn slider_row(
    title: &str,
    subtitle: &str,
    (min, max): (f64, f64),
    value: f64,
    format: fn(f64) -> String,
) -> (adw::ActionRow, gtk::Scale) {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, 1.0);
    scale.set_value(value);
    scale.set_round_digits(0);
    scale.set_draw_value(true);
    scale.set_value_pos(gtk::PositionType::Left);
    scale.set_width_request(200);
    scale.set_valign(gtk::Align::Center);
    scale.set_format_value_func(move |_, value| format(value));

    let row = adw::ActionRow::new();
    row.set_title(title);
    if !subtitle.is_empty() {
        row.set_subtitle(subtitle);
    }
    row.add_suffix(&scale);
    (row, scale)
}

/// The options with an entry to leave the setting unchanged, and the selected index.
fn with_unchanged(
    options: &[String],
    value: Option<&str>,
    name: fn(&str) -> String,
) -> (Vec<String>, usize) {
    let selected = value
        .and_then(|value| options.iter().position(|option| option == value))
        .map_or(0, |idx| idx + 1);
    let options = std::iter::once(UNCHANGED.to_owned())
        .chain(options.iter().map(|option| name(option)))
        .collect();
    (options, selected)
}

/// The option selected in a list created by [`with_unchanged`].
fn selected_option(options: &[String], selected: u32) -> Option<String> {
    (selected as usize)
        .checked_sub(1)
        .and_then(|idx| options.get(idx))
        .cloned()
}

/// Frequency in kHz from a value in MHz, rounded to 100 MHz.
/// `None` (the full range of the CPU) at the limits.
fn frequency(value: f64, min: u32, max: u32) -> Option<u32> {
    if value <= min as f64 / 1000.0 + 0.5 || value >= max as f64 / 1000.0 - 0.5 {
        None
    } else {
        Some(((value / 100.0).round() * 100.0) as u32 * 1000)
    }
}

pub fn fan_name(idx: usize, fans: usize) -> String {
    match (fans, idx) {
        (2, 0) => "CPU fan".to_owned(),
        (2, 1) => "GPU fan".to_owned(),
        _ => format!("Fan {}", idx + 1),
    }
}

pub fn power_limit_label(name: &str) -> (String, &'static str) {
    match name {
        "pl1" => (
            "Sustained power (PL1)".to_owned(),
            "Power the processor can use for a long time",
        ),
        "pl2" => (
            "Boost power (PL2)".to_owned(),
            "Power for a short time when the processor gets busy",
        ),
        "pl4" => (
            "Peak power (PL4)".to_owned(),
            "Highest power for very short peaks",
        ),
        name => (format!("Power limit {name}"), ""),
    }
}

pub fn charging_profile_name(name: &str) -> String {
    match name {
        "high_capacity" => "Full capacity".to_owned(),
        "balanced" => "Balanced".to_owned(),
        "stationary" => "Stationary".to_owned(),
        name => pretty_name(name),
    }
}

/// `balance_performance` -> `Balance performance`
pub fn pretty_name(name: &str) -> String {
    let name = name.replace('_', " ");
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => name,
    }
}

fn color_hex(color: &gtk::gdk::RGBA) -> String {
    let channel = |value: f32| (value * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        channel(color.red()),
        channel(color.green()),
        channel(color.blue())
    )
}
