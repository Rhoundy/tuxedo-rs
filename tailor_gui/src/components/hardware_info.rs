use relm4::gtk::prelude::{ButtonExt, GridExt, GtkWindowExt, OrientableExt, WidgetExt};
use relm4::{gtk, ComponentParts, ComponentSender, RelmWidgetExt, SimpleComponent};
use tailor_api::LedControllerMode;

use super::keyboard::function_group;
use super::profile_editor::{charging_profile_name, power_limit_label, pretty_name};
use crate::state::{hardware_capabilities, HardwareCapabilities};
use crate::templates;

pub struct HardwareInfo;

#[relm4::component(pub)]
impl SimpleComponent for HardwareInfo {
    type Init = ();
    type Input = ();
    type Output = ();

    view! {
        #[template]
        #[name = "window"]
        templates::DialogWindow {
            set_visible: true,
            set_default_size: (0, 0),

            gtk::Box {
                set_orientation: gtk::Orientation::Vertical,

                gtk::WindowHandle {
                    gtk::CenterBox {
                        #[wrap(Some)]
                        set_center_widget = &gtk::Label {
                            add_css_class: "title-4",
                            set_margin_all: 12,
                            set_label: "Hardware information"
                        },
                    },
                },

                // GNOME can make the dialog smaller than the list, so it scrolls
                // and the close button stays visible.
                gtk::ScrolledWindow {
                    set_hscrollbar_policy: gtk::PolicyType::Never,
                    set_propagate_natural_width: true,
                    set_propagate_natural_height: true,
                    set_vexpand: true,

                    #[name = "grid"]
                    gtk::Grid {
                        set_margin_all: 18,
                        set_row_spacing: 8,
                        set_column_spacing: 24,
                        set_halign: gtk::Align::Center,
                    },
                },

                gtk::Separator,

                gtk::Box {
                    set_orientation: gtk::Orientation::Horizontal,
                    add_css_class: "response-area",

                    gtk::Button {
                        set_label: "Close",
                        set_hexpand: true,
                        #[iterate]
                        add_css_class: &["flat", "suggested"],
                        connect_clicked: move |btn| {
                            let window = btn.toplevel_window().unwrap();
                            window.destroy();
                        },
                    },
                }
            }
        }
    }

    fn init(
        _init: Self::Init,
        root: Self::Root,
        _sender: ComponentSender<Self>,
    ) -> ComponentParts<Self> {
        let model = HardwareInfo;
        let widgets = view_output!();

        let info = hardware_capabilities().unwrap();
        for (row, (name, value)) in hardware_rows(info).into_iter().enumerate() {
            let name = gtk::Label::builder()
                .label(name)
                .halign(gtk::Align::Start)
                .valign(gtk::Align::Start)
                .css_classes(["dim-label"])
                .build();
            // Long values wrap, so the dialog keeps a normal width.
            let value = gtk::Label::builder()
                .label(value)
                .halign(gtk::Align::Start)
                .xalign(0.0)
                .wrap(true)
                .max_width_chars(40)
                .build();
            widgets.grid.attach(&name, 0, row as i32, 1, 1);
            widgets.grid.attach(&value, 1, row as i32, 1, 1);
        }

        ComponentParts { model, widgets }
    }
}

/// The rows of the dialog as (name, value).
fn hardware_rows(info: &HardwareCapabilities) -> Vec<(String, String)> {
    let mut rows = vec![("Fans".to_owned(), info.num_of_fans.to_string())];

    // One row per LED group, like on the keyboard page: a keyboard with
    // one LED per key has many LEDs that belong together.
    let mut groups: Vec<(&str, &str, LedControllerMode, usize)> = Vec::new();
    for device in &info.led_devices {
        let function = function_group(&device.function);
        match groups
            .iter_mut()
            .find(|group| group.0 == device.device_name && group.1 == function)
        {
            Some(group) => group.3 += 1,
            None => groups.push((&device.device_name, function, device.mode, 1)),
        }
    }
    if groups.is_empty() {
        rows.push(("Lights".to_owned(), "Not available".to_owned()));
    }
    for (_, function, mode, count) in groups {
        let name = match function {
            "kbd_backlight" => "Keyboard backlight".to_owned(),
            "lightbar" => "Light bar".to_owned(),
            function => pretty_name(function),
        };
        let mode = match mode {
            LedControllerMode::Monochrome => "Single color",
            _ => "RGB",
        };
        let value = if count > 1 {
            format!("{mode}, {count} LEDs")
        } else {
            mode.to_owned()
        };
        rows.push((name, value));
    }

    let performance = match &info.performance_profiles {
        Some(profiles) if !profiles.is_empty() => profiles.join(", "),
        _ => "Not available".to_owned(),
    };
    rows.push(("Performance profiles".to_owned(), performance));

    let power = &info.power;
    for tdp in &power.tdp {
        let (name, _) = power_limit_label(&tdp.name);
        rows.push((name, format!("{}–{} W", tdp.min, tdp.max)));
    }
    if let Some(cpu) = &power.cpu {
        rows.push((
            "Processor frequency".to_owned(),
            format!(
                "{}–{} MHz",
                cpu.min_frequency / 1000,
                cpu.max_frequency / 1000
            ),
        ));
        let governors: Vec<String> = cpu
            .available_governors
            .iter()
            .map(|governor| pretty_name(governor))
            .collect();
        rows.push(("Governors".to_owned(), governors.join(", ")));
    }
    if let Some(ctgp) = &power.ctgp {
        let value = match ctgp.max {
            Some(max) => format!("Up to +{max} W"),
            None => "Available, limit unknown".to_owned(),
        };
        rows.push(("Graphics power boost (cTGP)".to_owned(), value));
    }
    if let Some(charging) = &power.charging {
        let profiles: Vec<String> = charging
            .available
            .iter()
            .map(|profile| charging_profile_name(profile))
            .collect();
        rows.push(("Charging profiles".to_owned(), profiles.join(", ")));
    }

    rows
}
