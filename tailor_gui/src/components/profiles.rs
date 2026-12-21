use adw::prelude::{ActionRowExt, NavigationPageExt, PreferencesGroupExt, PreferencesRowExt};
use futures::StreamExt;
use gtk::prelude::{BoxExt, ButtonExt, CheckButtonExt, ListBoxRowExt, WidgetExt};
use relm4::{
    adw, gtk, Component, ComponentController, ComponentParts, ComponentSender, Controller,
};
use relm4_icons::icon_names;
use tailor_api::ProfileInfo;

use super::new_entry::{NewEntryDialog, NewEntryInit, NewEntryOutput};
use super::profile_editor::{
    ProfileEditor, ProfileEditorInit, ProfileEditorInput, ProfileEditorOutput,
};
use crate::app::FullProfileInfo;
use crate::state::{TailorStateMsg, STATE};

pub struct Profiles {
    profiles: Vec<FullProfileInfo>,
    active_profile: String,
    fan_profiles: Vec<String>,
    group: adw::PreferencesGroup,
    rows: Vec<adw::ActionRow>,
    /// All radio buttons of the rows belong to this group.
    radio_group: gtk::CheckButton,
    navigation: adw::NavigationView,
    editor: Option<(String, Controller<ProfileEditor>, adw::NavigationPage)>,
}

#[derive(Debug)]
pub enum ProfilesInput {
    StateChanged {
        profiles: Vec<FullProfileInfo>,
        active_profile: String,
        fan_profiles: Vec<String>,
    },
    Activate(String),
    Open(String),
    Add,
    EditorClosed,
    Deleted,
    Renamed(String),
}

impl Component for Profiles {
    type CommandOutput = ();
    type Init = ();
    type Input = ProfilesInput;
    type Output = ();
    type Root = adw::NavigationView;
    type Widgets = ();

    fn init_root() -> Self::Root {
        adw::NavigationView::new()
    }

    fn init(
        _: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        STATE.subscribe(sender.input_sender(), |state| {
            let state = state.unwrap();
            ProfilesInput::StateChanged {
                profiles: state.profiles.clone(),
                active_profile: state.active_profile_name.clone(),
                fan_profiles: state.fan_profiles.clone(),
            }
        });

        let add_button = gtk::Button::from_icon_name(icon_names::PLUS);
        add_button.set_tooltip_text(Some("Add a profile"));
        {
            let sender = sender.clone();
            add_button.connect_clicked(move |_| sender.input(ProfilesInput::Add));
        }
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new("Profiles", "")));
        header.pack_start(&add_button);

        let group = adw::PreferencesGroup::new();
        group.set_description(Some(
            "The selected profile is active. Click a profile to change its settings.",
        ));
        let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.append(&group);
        let clamp = adw::Clamp::new();
        clamp.set_margin_top(10);
        clamp.set_margin_bottom(10);
        clamp.set_child(Some(&content));
        let scrolled = gtk::ScrolledWindow::new();
        scrolled.set_child(Some(&clamp));

        let view = adw::ToolbarView::new();
        view.add_top_bar(&header);
        view.set_content(Some(&scrolled));
        root.add(&adw::NavigationPage::new(&view, "Profiles"));

        {
            let sender = sender.clone();
            root.connect_popped(move |_, _| sender.input(ProfilesInput::EditorClosed));
        }

        let model = Self {
            profiles: Vec::new(),
            active_profile: String::new(),
            fan_profiles: Vec::new(),
            group,
            rows: Vec::new(),
            radio_group: gtk::CheckButton::new(),
            navigation: root,
            editor: None,
        };
        ComponentParts { model, widgets: () }
    }

    fn update(&mut self, input: Self::Input, sender: ComponentSender<Self>, root: &Self::Root) {
        match input {
            ProfilesInput::StateChanged {
                profiles,
                active_profile,
                fan_profiles,
            } => {
                self.profiles = profiles;
                self.active_profile = active_profile;
                self.fan_profiles = fan_profiles;
                self.rebuild_rows(&sender);

                if let Some((name, editor, _)) = &self.editor {
                    editor.emit(ProfileEditorInput::SetActive(name == &self.active_profile));
                    editor.emit(ProfileEditorInput::SetProfileNames(self.names()));
                }
            }
            ProfilesInput::Activate(name) => {
                if name != self.active_profile {
                    STATE.emit(TailorStateMsg::SetActiveProfile(name));
                }
            }
            ProfilesInput::Open(name) => {
                let Some(profile) = self.profiles.iter().find(|p| p.name == name) else {
                    return;
                };
                let editor = ProfileEditor::builder()
                    .launch(ProfileEditorInit {
                        name: name.clone(),
                        info: profile.data.clone(),
                        active: name == self.active_profile,
                        fan_profiles: self.fan_profiles.clone(),
                        profile_names: self.names(),
                    })
                    .forward(sender.input_sender(), |output| match output {
                        ProfileEditorOutput::Deleted => ProfilesInput::Deleted,
                        ProfileEditorOutput::Renamed(name) => ProfilesInput::Renamed(name),
                    });
                let page = adw::NavigationPage::new(editor.widget(), &name);
                self.navigation.push(&page);
                self.editor = Some((name, editor, page));
            }
            // Only editors are pushed onto the profile list.
            ProfilesInput::EditorClosed => self.editor = None,
            ProfilesInput::Deleted => {
                self.navigation.pop();
            }
            ProfilesInput::Renamed(name) => {
                if let Some((editor_name, _, page)) = &mut self.editor {
                    page.set_title(&name);
                    *editor_name = name;
                }
            }
            ProfilesInput::Add => {
                let mut new_profile = NewEntryDialog::builder()
                    .transient_for(root)
                    .launch(NewEntryInit {
                        profiles: self.names(),
                        info: "Add profile".to_string(),
                    })
                    .into_stream();
                relm4::spawn_local(async move {
                    if let Some(NewEntryOutput { name, based_of }) =
                        new_profile.next().await.unwrap()
                    {
                        STATE.emit(TailorStateMsg::CopyProfile {
                            from: based_of,
                            to: name,
                        });
                    }
                });
            }
        }
    }
}

impl Profiles {
    fn names(&self) -> Vec<String> {
        self.profiles.iter().map(|p| p.name.clone()).collect()
    }

    fn rebuild_rows(&mut self, sender: &ComponentSender<Self>) {
        for row in self.rows.drain(..) {
            self.group.remove(&row);
        }

        for profile in &self.profiles {
            let row = adw::ActionRow::new();
            row.set_use_markup(false);
            row.set_title(&profile.name);
            row.set_subtitle(&summary(&profile.data));
            row.set_activatable(true);

            let radio = gtk::CheckButton::new();
            radio.set_group(Some(&self.radio_group));
            radio.set_valign(gtk::Align::Center);
            radio.set_tooltip_text(Some("Activate this profile"));
            // Before connecting, so that showing the state doesn't activate the profile again.
            radio.set_active(profile.name == self.active_profile);
            {
                let sender = sender.clone();
                let name = profile.name.clone();
                radio.connect_toggled(move |radio| {
                    if radio.is_active() {
                        sender.input(ProfilesInput::Activate(name.clone()));
                    }
                });
            }
            row.add_prefix(&radio);
            let (icon, color, tooltip) = category(&profile.data);
            let badge = gtk::Image::from_icon_name(icon);
            badge.add_css_class("badge");
            badge.add_css_class(color);
            badge.set_valign(gtk::Align::Center);
            badge.set_tooltip_text(Some(tooltip));
            row.add_prefix(&badge);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            {
                let sender = sender.clone();
                let name = profile.name.clone();
                row.connect_activated(move |_| sender.input(ProfilesInput::Open(name.clone())));
            }

            self.group.add(&row);
            self.rows.push(row);
        }
    }
}

/// Icon, color and description of a profile, from its sustained power limit.
fn category(info: &ProfileInfo) -> (&'static str, &'static str, &'static str) {
    match info.tdp.as_ref().and_then(|tdp| tdp.first()) {
        None => (
            icon_names::SETTINGS_REGULAR,
            "slate",
            "Keeps the current power settings",
        ),
        Some(..=30) => (icon_names::LEAF_TWO_REGULAR, "green", "Power saving"),
        Some(..=80) => (icon_names::SPEEDOMETER, "blue", "Balanced"),
        Some(_) => (icon_names::FIRE, "red", "Performance"),
    }
}

/// Short description of the most important settings.
fn summary(info: &ProfileInfo) -> String {
    let mut parts = Vec::new();
    if let Some(tdp) = &info.tdp {
        let values: Vec<String> = tdp.iter().map(i32::to_string).collect();
        parts.push(format!("CPU {} W", values.join(" / ")));
    }
    if let Some(max) = info.cpu.as_ref().and_then(|cpu| cpu.max_frequency) {
        parts.push(format!("up to {:.1} GHz", max as f64 / 1_000_000.0));
    }
    if let Some(offset) = info.ctgp_offset.filter(|offset| *offset > 0) {
        parts.push(format!("GPU +{offset} W"));
    }
    if parts.is_empty() {
        // Profiles without power settings keep those of the previous profile.
        "Keeps the current power settings".to_owned()
    } else {
        parts.join(" · ")
    }
}
