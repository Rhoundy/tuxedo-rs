//! Drawings: gauges for the dashboard and charts of fan curves.

use std::f64::consts::PI;

use gtk::cairo::{Context, FontSlant, FontWeight, LineCap};
use gtk::gdk::RGBA;
use gtk::prelude::WidgetExt;
use relm4::gtk;
use tailor_api::FanProfilePoint;

/// Colors of the current theme.
pub struct Colors {
    pub foreground: RGBA,
    pub accent: RGBA,
    pub warning: RGBA,
    pub error: RGBA,
    pub success: RGBA,
    /// Font family of the user interface, for example "Adwaita Sans".
    pub font: String,
}

impl Default for Colors {
    fn default() -> Self {
        Self::new()
    }
}

impl Colors {
    pub fn new() -> Self {
        let color = |class: Option<&str>| {
            let label = gtk::Label::new(None);
            if let Some(class) = class {
                label.add_css_class(class);
            }
            label.color()
        };
        Self {
            foreground: color(None),
            accent: color(Some("accent")),
            warning: color(Some("warning")),
            error: color(Some("error")),
            success: color(Some("success")),
            font: ui_font(),
        }
    }
}

/// The font family of the user interface. GTK settings name it with the size,
/// for example "Adwaita Sans 11".
fn ui_font() -> String {
    gtk::Settings::default()
        .and_then(|settings| settings.gtk_font_name())
        .map(|name| match name.rsplit_once(' ') {
            Some((family, size)) if size.parse::<f64>().is_ok() => family.to_owned(),
            _ => name.to_string(),
        })
        .unwrap_or_else(|| "Sans".to_owned())
}

pub fn set_color(ctx: &Context, color: &RGBA, alpha: f64) {
    ctx.set_source_rgba(
        color.red() as f64,
        color.green() as f64,
        color.blue() as f64,
        color.alpha() as f64 * alpha,
    );
}

/// Text in the font of the user interface, centered vertically at `y`.
/// `align` is 0 for left, 0.5 for centered and 1 for right aligned text.
fn draw_text(
    ctx: &Context,
    font: &str,
    text: &str,
    (size, bold): (f64, bool),
    (x, y): (f64, f64),
    align: f64,
) {
    let weight = if bold {
        FontWeight::Bold
    } else {
        FontWeight::Normal
    };
    ctx.select_font_face(font, FontSlant::Normal, weight);
    ctx.set_font_size(size);
    if let Ok(extents) = ctx.text_extents(text) {
        ctx.move_to(
            x - extents.width() * align - extents.x_bearing(),
            y - extents.height() / 2.0 - extents.y_bearing(),
        );
        ctx.show_text(text).ok();
    }
}

/// A ring that is filled up to `fraction` (0 to 1), with the value in the middle.
pub fn draw_gauge(
    ctx: &Context,
    width: f64,
    height: f64,
    fraction: Option<f64>,
    text: &str,
    color: &RGBA,
    colors: &Colors,
) {
    let line_width = 7.0;
    let radius = ((width / 2.0).min(height * 0.55) - line_width).max(10.0);
    let (cx, cy) = (width / 2.0, height * 0.55);
    let (start, end) = (0.75 * PI, 2.25 * PI);

    ctx.set_line_width(line_width);
    ctx.set_line_cap(LineCap::Round);

    // A faint track in the same color
    ctx.new_path();
    ctx.arc(cx, cy, radius, start, end);
    set_color(ctx, color, 0.15);
    ctx.stroke().ok();

    if let Some(fraction) = fraction {
        let fraction = fraction.clamp(0.0, 1.0);
        ctx.new_path();
        ctx.arc(
            cx,
            cy,
            radius,
            start,
            start + (end - start) * fraction.max(0.005),
        );
        set_color(ctx, color, 1.0);
        ctx.stroke().ok();
    }

    // Fit the text inside the ring.
    let mut size = radius * 0.4;
    ctx.select_font_face(&colors.font, FontSlant::Normal, FontWeight::Normal);
    ctx.set_font_size(size);
    if let Ok(extents) = ctx.text_extents(text) {
        let available = (radius - line_width) * 1.6;
        if extents.width() > available {
            size *= available / extents.width();
        }
    }
    set_color(ctx, &colors.foreground, 1.0);
    draw_text(ctx, &colors.font, text, (size, false), (cx, cy), 0.5);
}

/// Area of a chart, leaving space for the labels of the axes.
pub struct ChartArea {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

impl ChartArea {
    pub const MARGIN_LEFT: f64 = 46.0;
    pub const MARGIN_TOP: f64 = 10.0;
    pub const MARGIN_RIGHT: f64 = 14.0;
    pub const MARGIN_BOTTOM: f64 = 30.0;

    pub fn new(width: f64, height: f64) -> Self {
        Self {
            left: Self::MARGIN_LEFT,
            top: Self::MARGIN_TOP,
            width: (width - Self::MARGIN_LEFT - Self::MARGIN_RIGHT).max(1.0),
            height: (height - Self::MARGIN_TOP - Self::MARGIN_BOTTOM).max(1.0),
        }
    }
}

/// Grid and labels for temperatures (x) and fan speeds (y). `temp_to_x` and `fan_to_y`
/// map values to coordinates inside `area`.
pub fn draw_fan_axes(
    ctx: &Context,
    area: &ChartArea,
    temps: impl Iterator<Item = u8>,
    temp_to_x: impl Fn(f64) -> f64,
    fan_to_y: impl Fn(f64) -> f64,
    colors: &Colors,
) {
    ctx.set_line_width(1.0);
    for fan in (0..=100).step_by(20) {
        let y = area.top + fan_to_y(fan as f64);
        ctx.new_path();
        ctx.move_to(area.left, y);
        ctx.line_to(area.left + area.width, y);
        set_color(ctx, &colors.foreground, if fan == 0 { 0.4 } else { 0.1 });
        ctx.stroke().ok();
        set_color(ctx, &colors.foreground, 0.7);
        draw_text(
            ctx,
            &colors.font,
            &format!("{fan}%"),
            (11.0, false),
            (area.left - 8.0, y),
            1.0,
        );
    }
    for temp in temps {
        let x = area.left + temp_to_x(temp as f64);
        ctx.new_path();
        ctx.move_to(x, area.top);
        ctx.line_to(x, area.top + area.height);
        set_color(ctx, &colors.foreground, 0.1);
        ctx.stroke().ok();
        set_color(ctx, &colors.foreground, 0.7);
        draw_text(
            ctx,
            &colors.font,
            &format!("{temp}°C"),
            (11.0, false),
            (x, area.top + area.height + 16.0),
            0.5,
        );
    }
}

/// Chart of fan curves (temperature from 20 °C to 100 °C, fan speed from 0 to 100 %).
pub fn draw_fan_curves(
    ctx: &Context,
    width: f64,
    height: f64,
    curves: &[(&[FanProfilePoint], &RGBA)],
    colors: &Colors,
) {
    let area = ChartArea::new(width, height);
    let temp_to_x = |temp: f64| (temp.clamp(20.0, 100.0) - 20.0) * area.width / 80.0;
    let fan_to_y = |fan: f64| area.height - fan.clamp(0.0, 100.0) * area.height / 100.0;

    draw_fan_axes(
        ctx,
        &area,
        (20..=100).step_by(10),
        temp_to_x,
        fan_to_y,
        colors,
    );

    ctx.set_line_width(3.0);
    ctx.set_line_cap(LineCap::Round);
    for (points, color) in curves {
        let Some(first) = points.first() else {
            continue;
        };
        ctx.new_path();
        // tailord uses the first speed below the first point and 100 % above the last point.
        ctx.move_to(area.left, area.top + fan_to_y(first.fan as f64));
        for point in points.iter() {
            ctx.line_to(
                area.left + temp_to_x(point.temp as f64),
                area.top + fan_to_y(point.fan as f64),
            );
        }
        if let Some(last) = points.last() {
            if last.temp < 100 {
                ctx.line_to(area.left + temp_to_x(last.temp as f64 + 1.0), area.top);
                ctx.line_to(area.left + area.width, area.top);
            }
        }
        set_color(ctx, color, 1.0);
        ctx.stroke().ok();
    }
}
