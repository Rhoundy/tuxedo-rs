use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::prelude::{BoxExt, DrawingAreaExt, DrawingAreaExtManual, OrientableExt, WidgetExt};
use relm4::{component, gtk, Component, ComponentParts, ComponentSender};
use tailor_api::FanInfo;

use super::chart::{self, Colors};
use super::illustrations::{rgb, BLUE, GREEN, ORANGE, RED};
use crate::state::{hardware_capabilities, tailor_connection, STATE};
use crate::templates;

const REFRESH_INTERVAL: Duration = Duration::from_secs(2);
/// Reading the power of the NVIDIA card delays its sleep, so read it rarely
/// while it's idle and could sleep. Its idle power hardly changes.
const GPU_POWER_INTERVAL: u32 = 8;
const NVIDIA_SMI_TIMEOUT: Duration = Duration::from_secs(5);
const CPUFREQ_DIR: &str = "/sys/devices/system/cpu/cpufreq";
const POWERCAP_DIR: &str = "/sys/class/powercap";
const PCI_DIR: &str = "/sys/bus/pci/devices";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sensor {
    Temperature(usize),
    FanSpeed(usize),
    CpuFrequency,
    CpuPower,
    GpuPower,
}

#[derive(Default)]
struct GaugeData {
    fraction: Option<f64>,
    text: String,
    color: u32,
}

struct Value {
    sensor: Sensor,
    /// Color of the section, like the device colors of Mission Center.
    color: u32,
    data: Rc<RefCell<GaugeData>>,
    gauge: gtk::DrawingArea,
}

/// Power of the dedicated NVIDIA graphics card.
#[derive(Debug, Clone, Copy)]
pub enum GpuPower {
    /// The card is sleeping. It isn't woken up just to read its power.
    Sleeping,
    /// Power and highest power limit in W
    Active(f64, Option<f64>),
}

pub struct Dashboard {
    active_profile: String,
    /// Highest power limit of the active profile in W.
    cpu_power_limit: Option<f64>,
    values: Vec<Value>,
}

#[derive(Debug)]
pub enum DashboardInput {
    ActiveProfile {
        name: String,
        cpu_power_limit: Option<f64>,
    },
}

#[derive(Debug)]
pub enum DashboardCommand {
    Update {
        fans: Vec<FanInfo>,
        /// Average of all cores in MHz
        cpu_frequency: Option<u32>,
        /// In W
        cpu_power: Option<f64>,
        /// The power of the CPU can be read.
        has_cpu_power: bool,
        /// `None` if there is no NVIDIA graphics card or its power can't be read.
        gpu_power: Option<GpuPower>,
        has_gpu: bool,
    },
}

#[component(pub)]
impl Component for Dashboard {
    type CommandOutput = DashboardCommand;
    type Init = ();
    type Input = DashboardInput;
    type Output = ();

    view! {
        #[template]
        templates::CustomClamp {
            #[template_child]
            clamp {
                set_maximum_size: 900,

                gtk::Box {
                    set_orientation: gtk::Orientation::Vertical,
                    set_spacing: 30,
                    set_margin_start: 18,
                    set_margin_end: 18,
                    set_margin_top: 6,

                    gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 2,

                        gtk::Label {
                            set_label: "Active profile",
                            set_halign: gtk::Align::Start,
                            add_css_class: "dim-label",
                        },
                        gtk::Label {
                            set_halign: gtk::Align::Start,
                            add_css_class: "title-1",
                            #[watch]
                            set_label: &model.active_profile,
                        },
                    },

                    #[local_ref]
                    cpu_section -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,
                        set_visible: false,

                        gtk::Label {
                            set_label: "Processor",
                            set_halign: gtk::Align::Start,
                            add_css_class: "heading",
                        },
                        #[local_ref]
                        cpu_box -> gtk::FlowBox {},
                    },

                    #[local_ref]
                    gpu_section -> gtk::Box {
                        set_orientation: gtk::Orientation::Vertical,
                        set_spacing: 12,
                        set_visible: false,

                        gtk::Label {
                            set_label: "Graphics card",
                            set_halign: gtk::Align::Start,
                            add_css_class: "heading",
                        },
                        #[local_ref]
                        gpu_box -> gtk::FlowBox {},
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
            let cpu_power_limit = state
                .profiles
                .iter()
                .find(|profile| profile.name == state.active_profile_name)
                .and_then(|profile| profile.data.tdp.as_ref())
                .and_then(|tdp| tdp.iter().max())
                .map(|max| *max as f64);
            DashboardInput::ActiveProfile {
                name: state.active_profile_name.clone(),
                cpu_power_limit,
            }
        });

        let cpu_section = gtk::Box::default();
        let gpu_section = gtk::Box::default();
        let flow_box = || {
            let flow_box = gtk::FlowBox::new();
            flow_box.set_selection_mode(gtk::SelectionMode::None);
            flow_box.set_homogeneous(true);
            flow_box.set_min_children_per_line(2);
            flow_box.set_max_children_per_line(4);
            flow_box.set_row_spacing(12);
            flow_box.set_column_spacing(12);
            flow_box
        };
        let cpu_box = flow_box();
        let gpu_box = flow_box();

        // Only read the sensors while the dashboard is shown.
        let visible = Arc::new(AtomicBool::new(false));
        {
            let visible = visible.clone();
            root.connect_map(move |_| visible.store(true, Ordering::Relaxed));
        }
        {
            let visible = visible.clone();
            root.connect_unmap(move |_| visible.store(false, Ordering::Relaxed));
        }

        sender.command(move |out, shutdown| {
            shutdown
                .register(async move {
                    let mut cpu_energy = CpuEnergy::new();
                    let gpu = nvidia_gpu();
                    let mut gpu_power = None;
                    // nvidia-smi doesn't answer if the driver has problems. A call that didn't
                    // answer in time is kept, so that only one runs at a time.
                    let mut gpu_read = None;
                    // Read the power at the start and when the card wakes up.
                    let mut read_gpu_now = true;
                    // A working card doesn't sleep, so its power is read every time.
                    let mut gpu_busy = false;
                    let mut count: u32 = 0;
                    loop {
                        if let (true, Some(connection)) =
                            (visible.load(Ordering::Relaxed), tailor_connection())
                        {
                            let fans = connection.get_fan_info().await.unwrap_or_default();
                            if let Some(gpu) = &gpu {
                                if !gpu_active(gpu) {
                                    gpu_power = Some(GpuPower::Sleeping);
                                    read_gpu_now = true;
                                } else if read_gpu_now
                                    || gpu_busy
                                    || gpu_drives_display(gpu)
                                    || count.is_multiple_of(GPU_POWER_INTERVAL)
                                {
                                    read_gpu_now = false;
                                    let read = gpu_read.get_or_insert_with(|| {
                                        tokio::task::spawn_blocking(gpu_power_draw)
                                    });
                                    let reading = match tokio::time::timeout(
                                        NVIDIA_SMI_TIMEOUT,
                                        read,
                                    )
                                    .await
                                    {
                                        Ok(reading) => {
                                            gpu_read = None;
                                            reading.ok().flatten()
                                        }
                                        Err(_) => None,
                                    };
                                    gpu_busy = reading.is_some_and(|(_, idle)| !idle);
                                    gpu_power = reading.map(|(power, _)| power);
                                }
                            }
                            count = count.wrapping_add(1);
                            let update = DashboardCommand::Update {
                                fans,
                                cpu_frequency: cpu_frequency(),
                                cpu_power: cpu_energy.power(),
                                has_cpu_power: cpu_energy.path.is_some(),
                                gpu_power,
                                has_gpu: gpu.is_some(),
                            };
                            if out.send(update).is_err() {
                                break;
                            }
                        }
                        tokio::time::sleep(REFRESH_INTERVAL).await;
                    }
                })
                .drop_on_shutdown()
        });

        let model = Self {
            active_profile: String::new(),
            cpu_power_limit: None,
            values: Vec::new(),
        };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, input: Self::Input, _sender: ComponentSender<Self>, _root: &Self::Root) {
        match input {
            DashboardInput::ActiveProfile {
                name,
                cpu_power_limit,
            } => {
                self.active_profile = name;
                self.cpu_power_limit = cpu_power_limit;
            }
        }
    }

    fn update_cmd_with_view(
        &mut self,
        widgets: &mut Self::Widgets,
        message: Self::CommandOutput,
        sender: ComponentSender<Self>,
        _root: &Self::Root,
    ) {
        match message {
            DashboardCommand::Update {
                fans,
                cpu_frequency,
                cpu_power,
                has_cpu_power,
                gpu_power,
                has_gpu,
            } => {
                if self.values.is_empty() {
                    self.create_values(widgets, has_cpu_power, has_gpu);
                }
                self.update_values(&fans, cpu_frequency, cpu_power, gpu_power);
            }
        }
        self.update_view(widgets, sender);
    }
}

impl Dashboard {
    fn create_values(&mut self, widgets: &DashboardWidgets, has_cpu_power: bool, has_gpu: bool) {
        let fans = hardware_capabilities().map_or(0, |caps| caps.num_of_fans as usize);

        // On TUXEDO laptops with two fans, the first one cools the CPU and the second one the GPU.
        let mut cpu = vec![(Sensor::CpuFrequency, "Frequency")];
        if has_cpu_power {
            cpu.push((Sensor::CpuPower, "Power"));
        }
        let mut gpu = Vec::new();
        if fans >= 1 {
            cpu.insert(0, (Sensor::Temperature(0), "Temperature"));
            cpu.push((Sensor::FanSpeed(0), "Fan"));
        }
        if fans >= 2 {
            gpu.push((Sensor::Temperature(1), "Temperature"));
        }
        if has_gpu {
            gpu.push((Sensor::GpuPower, "Power"));
        }
        if fans >= 2 {
            gpu.push((Sensor::FanSpeed(1), "Fan"));
        }

        let colors = Rc::new(Colors::new());
        for (sensors, section, flow_box, color) in [
            (cpu, &widgets.cpu_section, &widgets.cpu_box, BLUE),
            (gpu, &widgets.gpu_section, &widgets.gpu_box, GREEN),
        ] {
            section.set_visible(!sensors.is_empty());
            for (sensor, title) in sensors {
                let data = Rc::new(RefCell::new(GaugeData {
                    text: "–".to_owned(),
                    color,
                    ..GaugeData::default()
                }));
                let gauge = gtk::DrawingArea::new();
                gauge.set_content_width(120);
                gauge.set_content_height(100);
                {
                    let data = data.clone();
                    let colors = colors.clone();
                    gauge.set_draw_func(move |_, ctx, width, height| {
                        let data = data.borrow();
                        chart::draw_gauge(
                            ctx,
                            width as f64,
                            height as f64,
                            data.fraction,
                            &data.text,
                            &rgb(data.color),
                            &colors,
                        );
                    });
                }
                let caption = gtk::Label::new(Some(title));
                caption.add_css_class("dim-label");
                let cell = gtk::Box::new(gtk::Orientation::Vertical, 0);
                cell.append(&gauge);
                cell.append(&caption);
                flow_box.append(&cell);
                self.values.push(Value {
                    sensor,
                    color,
                    data,
                    gauge,
                });
            }
        }
    }

    fn update_values(
        &self,
        fans: &[FanInfo],
        cpu_frequency: Option<u32>,
        cpu_power: Option<f64>,
        gpu_power: Option<GpuPower>,
    ) {
        let max_frequency = hardware_capabilities()
            .and_then(|caps| caps.power.cpu.as_ref())
            .map(|cpu| cpu.max_frequency as f64 / 1000.0);

        for value in &self.values {
            let mut data = value.data.borrow_mut();
            data.color = value.color;
            match value.sensor {
                Sensor::Temperature(idx) => {
                    let temp = fans.get(idx).and_then(|fan| fan.temperature);
                    data.fraction = temp.map(|temp| temp as f64 / 100.0);
                    data.text = temp.map_or("–".to_owned(), |temp| format!("{temp} °C"));
                    // Warn about high temperatures.
                    match temp {
                        Some(90..) => data.color = RED,
                        Some(75..) => data.color = ORANGE,
                        _ => {}
                    }
                }
                Sensor::FanSpeed(idx) => {
                    let speed = fans.get(idx).and_then(|fan| fan.speed);
                    data.fraction = speed.map(|speed| speed as f64 / 100.0);
                    data.text = speed.map_or("–".to_owned(), |speed| format!("{speed} %"));
                }
                Sensor::CpuFrequency => {
                    data.fraction = cpu_frequency
                        .map(f64::from)
                        .zip(max_frequency)
                        .map(|(freq, max)| freq / max);
                    data.text = cpu_frequency.map_or("–".to_owned(), |freq| {
                        format!("{:.2} GHz", freq as f64 / 1000.0)
                    });
                }
                Sensor::CpuPower => {
                    data.fraction = cpu_power
                        .zip(self.cpu_power_limit)
                        .map(|(power, limit)| power / limit);
                    data.text = cpu_power.map_or("–".to_owned(), |power| format!("{power:.0} W"));
                }
                Sensor::GpuPower => {
                    (data.fraction, data.text) = match gpu_power {
                        Some(GpuPower::Active(power, limit)) => {
                            (limit.map(|limit| power / limit), format!("{power:.0} W"))
                        }
                        Some(GpuPower::Sleeping) => (Some(0.0), "Off".to_owned()),
                        None => (None, "–".to_owned()),
                    };
                }
            }
            drop(data);
            value.gauge.queue_draw();
        }
    }
}

/// Average frequency of all CPU cores in MHz.
fn cpu_frequency() -> Option<u32> {
    let frequencies: Vec<u64> = std::fs::read_dir(CPUFREQ_DIR)
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("scaling_cur_freq")).ok())
        .filter_map(|value| value.trim().parse().ok())
        .collect();
    let count = frequencies.len() as u64;
    (count > 0).then(|| (frequencies.iter().sum::<u64>() / count / 1000) as u32)
}

/// Power of the CPU package from its energy counter (RAPL).
struct CpuEnergy {
    path: Option<PathBuf>,
    max_range: u64,
    last: Option<(u64, Instant)>,
}

impl CpuEnergy {
    fn new() -> Self {
        let path = std::fs::read_dir(POWERCAP_DIR)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| {
                std::fs::read_to_string(path.join("name"))
                    .is_ok_and(|name| name.trim() == "package-0")
            })
            // Newer kernels only allow root to read the energy counter.
            .filter(|path| read_number(&path.join("energy_uj")).is_some());
        let max_range = path
            .as_ref()
            .and_then(|path| read_number(&path.join("max_energy_range_uj")))
            .unwrap_or(u64::MAX);
        Self {
            path,
            max_range,
            last: None,
        }
    }

    /// Average power in W since the last call.
    fn power(&mut self) -> Option<f64> {
        let energy = read_number(&self.path.as_ref()?.join("energy_uj"))?;
        let now = Instant::now();
        let power = self.last.map(|(last_energy, last_time)| {
            // The counter starts at 0 again after its maximum.
            let used = if energy >= last_energy {
                energy - last_energy
            } else {
                self.max_range - last_energy + energy
            };
            used as f64 / 1_000_000.0 / now.duration_since(last_time).as_secs_f64()
        });
        self.last = Some((energy, now));
        power
    }
}

fn read_number(path: &std::path::Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The PCI device of the NVIDIA graphics card, if there is one.
fn nvidia_gpu() -> Option<PathBuf> {
    std::fs::read_dir(PCI_DIR)
        .ok()?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .find(|path| {
            let read = |name: &str| std::fs::read_to_string(path.join(name)).unwrap_or_default();
            read("vendor").trim() == "0x10de"
                && ["0x0300", "0x0302"]
                    .iter()
                    .any(|class| read("class").starts_with(class))
        })
}

/// Check if the NVIDIA graphics card is awake, without waking it up.
fn gpu_active(device: &std::path::Path) -> bool {
    std::fs::read_to_string(device.join("power/runtime_status"))
        .is_ok_and(|status| status.trim() == "active")
}

/// Check if a monitor is connected to the NVIDIA graphics card. It can't sleep then.
fn gpu_drives_display(device: &std::path::Path) -> bool {
    let Ok(cards) = std::fs::read_dir(device.join("drm")) else {
        return false;
    };
    cards.filter_map(Result::ok).any(|card| {
        // Connectors of `card0` are called like `card0-DP-1`.
        let prefix = format!("{}-", card.file_name().to_string_lossy());
        std::fs::read_dir(card.path())
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .any(|connector| {
                connector.file_name().to_string_lossy().starts_with(&prefix)
                    && std::fs::read_to_string(connector.path().join("status"))
                        .is_ok_and(|status| status.trim() == "connected")
            })
    })
}

/// Power of the NVIDIA graphics card and whether it's idle.
/// Only call this if it's awake.
fn gpu_power_draw() -> Option<(GpuPower, bool)> {
    let output = std::process::Command::new("nvidia-smi")
        .args([
            "--query-gpu=power.draw,power.max_limit,pstate",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    let output = String::from_utf8(output.stdout).ok()?;
    parse_gpu_power(output.lines().next()?)
}

/// Parse a line like `8.75, 175.00, P8` of `nvidia-smi`.
fn parse_gpu_power(line: &str) -> Option<(GpuPower, bool)> {
    let mut values = line.split(',').map(str::trim);
    // Values that aren't supported are reported as "[N/A]".
    let power = values.next()?.parse::<f64>().ok()?;
    let limit = values
        .next()
        .and_then(|limit| limit.parse::<f64>().ok())
        .filter(|limit| *limit > 0.0);
    // P8 and higher are the idle performance states. An unknown state counts as
    // idle, so the card can still sleep.
    let idle = values
        .next()
        .and_then(|state| state.strip_prefix('P')?.parse::<u8>().ok())
        .is_none_or(|state| state >= 8);
    Some((GpuPower::Active(power, limit), idle))
}

#[cfg(test)]
mod test {
    use super::{parse_gpu_power, GpuPower};

    fn parse(line: &str) -> Option<(f64, Option<f64>, bool)> {
        parse_gpu_power(line).map(|(power, idle)| match power {
            GpuPower::Active(power, limit) => (power, limit, idle),
            GpuPower::Sleeping => unreachable!(),
        })
    }

    #[test]
    fn test_parse_gpu_power() {
        assert_eq!(parse("8.75, 175.00, P8"), Some((8.75, Some(175.0), true)));
        assert_eq!(
            parse("27.31, 175.00, P2"),
            Some((27.31, Some(175.0), false))
        );
        assert_eq!(parse("27.31, [N/A], P0"), Some((27.31, None, false)));
        assert_eq!(parse("9.00, 175.00, [N/A]"), Some((9.0, Some(175.0), true)));
        assert_eq!(parse("[N/A], [N/A], P8"), None);
    }
}
