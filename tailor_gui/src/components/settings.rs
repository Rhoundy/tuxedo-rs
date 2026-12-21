use adw::prelude::{ActionRowExt, ComboRowExt, PreferencesGroupExt, PreferencesRowExt};
use gtk::prelude::{BoxExt, OrientableExt, WidgetExt};
use relm4::{adw, component, gtk, Component, ComponentParts, ComponentSender};
use relm4_icons::icon_names;
use tailor_api::AutoProfiles;

use crate::state::{TailorStateMsg, STATE};
use crate::templates;

/// First entry of the drop-down lists, to keep the active profile.
const NO_AUTO_PROFILE: &str = "Don't switch";

pub struct Settings {
    names: Vec<String>,
    auto_profiles: AutoProfiles,
    ac_row: adw::ComboRow,
    battery_row: adw::ComboRow,
}

#[derive(Debug)]
pub enum SettingsInput {
    StateChanged {
        names: Vec<String>,
        auto_profiles: AutoProfiles,
    },
    /// The selection of a row changed. The row is read when handling this, because
    /// replacing its list of profiles briefly selects the first entry.
    Select { on_battery: bool },
}

#[component(pub)]
impl Component for Settings {
    type CommandOutput = ();
    type Init = ();
    type Input = SettingsInput;
    type Output = ();

    view! {
        #[template]
        templates::CustomClamp {
            #[template_child]
            clamp {
                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 24,
                    set_margin_start: 12,
                    set_margin_end: 12,

                    adw::PreferencesGroup {
                        set_title: "Automatic profile switching",
                        set_description: Some("tailord activates these profiles when the charger is connected or disconnected. You can still choose another profile at any time."),

                        #[local_ref]
                        ac_row -> adw::ComboRow {
                            set_title: "On AC power",
                            add_prefix = &gtk::Image::from_icon_name(icon_names::PLUG_CONNECTED_REGULAR),
                            connect_selected_notify[sender] => move |_| {
                                sender.input(SettingsInput::Select { on_battery: false });
                            },
                        },

                        #[local_ref]
                        battery_row -> adw::ComboRow {
                            set_title: "On battery",
                            add_prefix = &gtk::Image::from_icon_name(icon_names::BATTERY),
                            connect_selected_notify[sender] => move |_| {
                                sender.input(SettingsInput::Select { on_battery: true });
                            },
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
        STATE.subscribe(sender.input_sender(), |state| {
            let state = state.unwrap();
            SettingsInput::StateChanged {
                names: state.profiles.iter().map(|p| p.name.clone()).collect(),
                auto_profiles: state.auto_profiles.clone(),
            }
        });

        let ac_row = adw::ComboRow::new();
        let battery_row = adw::ComboRow::new();
        let model = Self {
            names: Vec::new(),
            auto_profiles: AutoProfiles::default(),
            ac_row: ac_row.clone(),
            battery_row: battery_row.clone(),
        };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, input: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match input {
            SettingsInput::StateChanged {
                names,
                auto_profiles,
            } => {
                if names == self.names && auto_profiles == self.auto_profiles {
                    return;
                }
                // Updating the rows reports the selection again,
                // which is ignored because it doesn't change anything.
                self.names = names;
                self.auto_profiles = auto_profiles;
                let options: Vec<&str> = std::iter::once(NO_AUTO_PROFILE)
                    .chain(self.names.iter().map(String::as_str))
                    .collect();
                for (row, profile) in [
                    (&self.ac_row, &self.auto_profiles.ac),
                    (&self.battery_row, &self.auto_profiles.battery),
                ] {
                    let selected = profile
                        .as_ref()
                        .and_then(|profile| self.names.iter().position(|name| name == profile))
                        .map_or(0, |idx| idx + 1);
                    row.set_model(Some(&gtk::StringList::new(&options)));
                    row.set_selected(selected as u32);
                }
            }
            SettingsInput::Select { on_battery } => {
                let row = if on_battery {
                    &self.battery_row
                } else {
                    &self.ac_row
                };
                let profile = (row.selected() as usize)
                    .checked_sub(1)
                    .and_then(|idx| self.names.get(idx))
                    .cloned();
                let mut auto_profiles = self.auto_profiles.clone();
                if on_battery {
                    auto_profiles.battery = profile;
                } else {
                    auto_profiles.ac = profile;
                }
                if auto_profiles != self.auto_profiles {
                    self.auto_profiles = auto_profiles.clone();
                    STATE.emit(TailorStateMsg::SetAutoProfiles(auto_profiles));
                }
            }
        }
    }
}
