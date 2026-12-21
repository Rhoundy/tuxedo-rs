use std::time::Duration;

use adw::prelude::NavigationPageExt;
use gtk::prelude::{
    ApplicationExt, ApplicationWindowExt, BoxExt, GtkWindowExt, IsA, ListBoxRowExt, OrientableExt,
    SettingsExt, WidgetExt,
};
use gtk::{gio, glib};
use relm4::actions::{RelmAction, RelmActionGroup};
use relm4::{
    adw, gtk, main_application, Component, ComponentController, ComponentParts, ComponentSender,
    Controller,
};
use relm4_icons::icon_names;
use tailor_api::ProfileInfo;

use crate::components::aquaris::Aquaris;
use crate::components::dashboard::Dashboard;
use crate::components::fan_list::FanList;
use crate::components::hardware_info::HardwareInfo;
use crate::components::keyboard::Keyboard;
use crate::components::profiles::Profiles;
use crate::components::settings::Settings;
use crate::config::{APP_ID, PROFILE};
use crate::modals::about::AboutDialog;
use crate::state::{initialize_tailor_state, TailorStateInner, STATE};

const CONNECT_ERROR_MSG: &str = r#"Please make sure <a href="https://github.com/AaronErhardt/tuxedo-rs#tailord">tailord</a> is running correctly on your system. Tailor will connect automatically once tailord becomes available."#;

/// Name, title and icon of the pages in the sidebar.
const PAGES: [(&str, &str, &str); 6] = [
    ("dashboard", "Dashboard", icon_names::HOME_REGULAR),
    (
        "profiles",
        "Profiles",
        icon_names::DOCUMENT_BULLET_LIST_REGULAR,
    ),
    (
        "fans",
        "Fan curves",
        icon_names::DATA_BAR_VERTICAL_ASCENDING_FILLED,
    ),
    ("keyboard", "Keyboard", icon_names::KEYBOARD_REGULAR),
    ("aquaris", "Aquaris", icon_names::DROP_REGULAR),
    ("settings", "Settings", icon_names::SETTINGS_REGULAR),
];

pub enum ConnectionState {
    Connecting,
    Ok,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullProfileInfo {
    pub name: String,
    pub data: ProfileInfo,
}

pub(super) struct App {
    about_dialog: Controller<AboutDialog>,
    connection_state: ConnectionState,
    error: Option<adw::Toast>,
}

#[derive(Debug)]
pub(super) enum Command {
    SetInitializedState { error: Option<String> },
}

#[derive(Debug)]
pub(super) enum AppMsg {
    AddError(String),
    Quit,
}

relm4::new_action_group!(pub(super) WindowActionGroup, "win");
relm4::new_stateless_action!(pub(super) ShortcutsAction, WindowActionGroup, "show-help-overlay");
relm4::new_stateless_action!(AboutAction, WindowActionGroup, "about");
relm4::new_stateless_action!(HardwareInfoAction, WindowActionGroup, "hw-info");

#[relm4::component(pub)]
impl Component for App {
    type CommandOutput = Command;
    type Init = ();
    type Input = AppMsg;
    type Output = ();

    menu! {
        primary_menu: {
            section! {
                "_Keyboard Shortcuts" => ShortcutsAction,
                "_Hardware information" => HardwareInfoAction,
                "_About Tailor" => AboutAction,
            }
        }
    }

    view! {
        main_window = adw::ApplicationWindow::new(&main_application()) {
            set_visible: true,
            set_width_request: 360,
            set_height_request: 300,
            connect_close_request[sender] => move |_| {
                sender.input(AppMsg::Quit);
                gtk::glib::Propagation::Stop
            },

            #[wrap(Some)]
            set_help_overlay: shortcuts = &gtk::Builder::from_resource(
                    "/com/github/aaronerhardt/Tailor/gtk/help-overlay.ui"
                )
                .object::<gtk::ShortcutsWindow>("help_overlay")
                .unwrap() -> gtk::ShortcutsWindow {
                    set_transient_for: Some(&main_window),
                    set_application: Some(&main_application()),
            },

            add_css_class?: if PROFILE == "Devel" {
                    Some("devel")
                } else {
                    None
                },

            adw::ToastOverlay {
                #[watch]
                add_toast?: model.error.clone(),

                #[transition(Crossfade)]
                match &model.connection_state {
                    ConnectionState::Ok => {
                        adw::NavigationSplitView {
                            set_min_sidebar_width: 200.0,
                            set_max_sidebar_width: 220.0,

                            #[wrap(Some)]
                            set_sidebar = &adw::NavigationPage {
                                set_title: "Tailor",

                                #[wrap(Some)]
                                set_child = &adw::ToolbarView {
                                    add_top_bar = &adw::HeaderBar {
                                        pack_end = &gtk::MenuButton {
                                            set_icon_name: icon_names::MENU_LARGE,
                                            set_menu_model: Some(&primary_menu),
                                        }
                                    },

                                    #[wrap(Some)]
                                    set_content = &gtk::ScrolledWindow {
                                        set_hscrollbar_policy: gtk::PolicyType::Never,

                                        #[local_ref]
                                        sidebar -> gtk::ListBox {
                                            add_css_class: "navigation-sidebar",
                                            connect_row_selected[stack] => move |_, row| {
                                                if let Some(row) = row {
                                                    stack.set_visible_child_name(&row.widget_name());
                                                }
                                            },
                                        },
                                    },
                                },
                            },

                            #[wrap(Some)]
                            set_content = &adw::NavigationPage {
                                set_title: "Tailor",

                                #[local_ref]
                                #[wrap(Some)]
                                set_child = stack_widget -> gtk::Stack {
                                    set_transition_type: gtk::StackTransitionType::Crossfade,
                                },
                            },
                        }
                    },
                    ConnectionState::Connecting => {
                        adw::ToolbarView {
                            add_top_bar = &adw::HeaderBar {},

                            #[name = "loading_box"]
                            #[wrap(Some)]
                            set_content = &gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 15,
                                set_valign: gtk::Align::Center,
                                set_vexpand: true,

                                gtk::Label {
                                    set_label: "Waiting for connection...",
                                    add_css_class: "title-header",
                                },
                                #[name = "spinner"]
                                gtk::Spinner {
                                    start: (),
                                }
                            }
                        }
                    },
                    ConnectionState::Error => {
                        adw::ToolbarView {
                            add_top_bar = &adw::HeaderBar {},

                            #[wrap(Some)]
                            set_content = &gtk::Box {
                                set_orientation: gtk::Orientation::Vertical,
                                set_spacing: 15,
                                set_valign: gtk::Align::Center,
                                set_vexpand: true,
                                set_margin_start: 12,
                                set_margin_end: 12,

                                gtk::Label {
                                    set_label: "Connection error",
                                    set_wrap: true,
                                    add_css_class: "title-header",
                                },
                                gtk::Label {
                                    set_label: CONNECT_ERROR_MSG,
                                    set_wrap: true,
                                    set_use_markup: true,
                                },
                                #[name = "err_spinner"]
                                gtk::Spinner {
                                    start: (),
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn pre_view() {
        // Update spinner
        let loading = matches!(&model.connection_state, ConnectionState::Connecting);
        spinner.set_spinning(loading);
        loading_box.set_visible(loading);

        let err = matches!(&model.connection_state, ConnectionState::Error);
        err_spinner.set_spinning(err);
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        STATE.subscribe_optional(sender.input_sender(), |state| {
            state.get().and_then(|state| {
                if state.changed(TailorStateInner::error()) {
                    state.error.clone().map(AppMsg::AddError)
                } else {
                    None
                }
            })
        });

        let about_dialog = AboutDialog::builder()
            .transient_for(&root)
            .launch(())
            .detach();

        let stack = gtk::Stack::new();
        let sidebar = gtk::ListBox::new();

        let mut dashboard = Dashboard::builder().launch(()).detach();
        dashboard.detach_runtime();
        let mut profiles = Profiles::builder().launch(()).detach();
        profiles.detach_runtime();
        let mut fan_list = FanList::builder().launch(()).detach();
        fan_list.detach_runtime();
        let mut keyboard = Keyboard::builder().launch(()).detach();
        keyboard.detach_runtime();
        let mut aquaris = Aquaris::builder().launch(()).detach();
        aquaris.detach_runtime();
        let mut settings = Settings::builder().launch(()).detach();
        settings.detach_runtime();

        for (name, title, icon) in PAGES {
            let widget: gtk::Widget = match name {
                "dashboard" => page(title, &**dashboard.widget()),
                // The profiles have their own header bars to navigate to the editor.
                "profiles" => profiles.widget().clone().into(),
                "fans" => page(title, &**fan_list.widget()),
                "keyboard" => page(title, &**keyboard.widget()),
                "aquaris" => page(title, &**aquaris.widget()),
                _ => page(title, &**settings.widget()),
            };
            stack.add_named(&widget, Some(name));
            sidebar.append(&sidebar_row(name, title, icon));
        }

        let model = Self {
            about_dialog,
            connection_state: ConnectionState::Connecting,
            error: None,
        };

        let stack_widget = &stack;
        let widgets = view_output!();

        sidebar.select_row(sidebar.row_at_index(0).as_ref());

        let shortcuts_action = {
            let shortcuts = widgets.shortcuts.clone();
            RelmAction::<ShortcutsAction>::new_stateless(move |_| {
                shortcuts.present();
            })
        };

        let hardware_action = {
            let window = widgets.main_window.clone();
            RelmAction::<HardwareInfoAction>::new_stateless(move |_| {
                HardwareInfo::builder()
                    .transient_for(&window)
                    .launch(())
                    .detach();
            })
        };

        let about_action = {
            let sender = model.about_dialog.sender().clone();
            RelmAction::<AboutAction>::new_stateless(move |_| {
                sender.send(()).unwrap();
            })
        };

        let mut actions = RelmActionGroup::<WindowActionGroup>::new();
        actions.add_action(shortcuts_action);
        actions.add_action(about_action);
        actions.add_action(hardware_action);
        actions.register_for_widget(&widgets.main_window);

        widgets.load_window_size();

        Self::initialize_connection(&sender, None);

        ComponentParts { model, widgets }
    }

    fn update(&mut self, message: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match message {
            AppMsg::AddError(error) => {
                self.error = Some(adw::Toast::new(&error));
            }
            AppMsg::Quit => main_application().quit(),
        }
    }

    fn update_cmd(
        &mut self,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            Command::SetInitializedState { error } => {
                if let Some(error) = error {
                    self.connection_state = ConnectionState::Error;
                    self.error = Some(adw::Toast::new(&error));
                    Self::initialize_connection(&sender, Some(Duration::from_secs(5)));
                } else {
                    self.connection_state = ConnectionState::Ok;
                }
            }
        }
    }

    fn shutdown(&mut self, widgets: &mut Self::Widgets, _output: relm4::Sender<Self::Output>) {
        widgets.save_window_size().unwrap();
    }
}

/// A page with a header bar.
fn page(title: &str, content: &impl IsA<gtk::Widget>) -> gtk::Widget {
    let header_bar = adw::HeaderBar::new();
    header_bar.set_title_widget(Some(&adw::WindowTitle::new(title, "")));
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header_bar);
    view.set_content(Some(content));
    view.into()
}

fn sidebar_row(name: &str, title: &str, icon: &str) -> gtk::ListBoxRow {
    let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row_box.set_margin_top(6);
    row_box.set_margin_bottom(6);
    row_box.set_margin_start(6);
    row_box.append(&gtk::Image::from_icon_name(icon));
    row_box.append(&gtk::Label::new(Some(title)));

    let row = gtk::ListBoxRow::new();
    row.set_child(Some(&row_box));
    row.set_widget_name(name);
    row
}

impl AppWidgets {
    fn save_window_size(&self) -> Result<(), glib::BoolError> {
        let settings = gio::Settings::new(APP_ID);
        let (width, height) = self.main_window.default_size();

        settings.set_int("window-width", width)?;
        settings.set_int("window-height", height)?;

        settings.set_boolean("is-maximized", self.main_window.is_maximized())?;

        Ok(())
    }

    fn load_window_size(&self) {
        let settings = gio::Settings::new(APP_ID);

        let width = settings.int("window-width");
        let height = settings.int("window-height");
        let is_maximized = settings.boolean("is-maximized");

        self.main_window.set_default_size(width, height);

        if is_maximized {
            self.main_window.maximize();
        }
    }
}

impl App {
    fn initialize_connection(sender: &ComponentSender<Self>, delay: Option<Duration>) {
        sender.oneshot_command(async move {
            if let Some(delay) = delay {
                tokio::time::sleep(delay).await;
            }
            Command::SetInitializedState {
                error: initialize_tailor_state().await.err(),
            }
        });
    }
}
