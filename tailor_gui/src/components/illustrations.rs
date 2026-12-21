//! Drawings of the laptop, its keyboard and the Aquaris.

use std::f64::consts::PI;

use gtk::cairo::{Context, LineCap};
use gtk::gdk::RGBA;
use relm4::gtk;
use tailor_api::Color;

use super::chart::{set_color, Colors};

/// Colors of the GNOME palette.
pub const BLUE: u32 = 0x3584e4;
pub const GREEN: u32 = 0x2ec27e;
pub const YELLOW: u32 = 0xf5c211;
pub const ORANGE: u32 = 0xff7800;
pub const RED: u32 = 0xe01b24;
pub const PURPLE: u32 = 0x9141ac;

pub fn rgb(hex: u32) -> RGBA {
    let channel = |shift: u32| ((hex >> shift) & 0xff) as f32 / 255.0;
    RGBA::new(channel(16), channel(8), channel(0), 1.0)
}

pub fn color_rgba(color: &Color, brightness: f64) -> RGBA {
    let channel = |value: u8| (value as f64 / 255.0 * brightness) as f32;
    RGBA::new(channel(color.r), channel(color.g), channel(color.b), 1.0)
}

fn rounded_rect(ctx: &Context, x: f64, y: f64, width: f64, height: f64, radius: f64) {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    ctx.new_sub_path();
    ctx.arc(x + width - radius, y + radius, radius, -PI / 2.0, 0.0);
    ctx.arc(
        x + width - radius,
        y + height - radius,
        radius,
        0.0,
        PI / 2.0,
    );
    ctx.arc(x + radius, y + height - radius, radius, PI / 2.0, PI);
    ctx.arc(x + radius, y + radius, radius, PI, 1.5 * PI);
    ctx.close_path();
}

/// A keyboard whose keys light up in the given color, with an optional light bar below.
pub fn draw_keyboard(
    ctx: &Context,
    width: f64,
    height: f64,
    keys: Option<(&Color, f64)>,
    light_bar: Option<(&Color, f64)>,
    colors: &Colors,
) {
    let (columns, rows) = (15.0, 6.0);
    let scale = (width / 330.0).min(height / 150.0);
    ctx.translate(
        (width - 330.0 * scale) / 2.0,
        (height - 150.0 * scale) / 2.0,
    );
    ctx.scale(scale, scale);

    // Body
    rounded_rect(ctx, 0.0, 0.0, 330.0, 132.0, 12.0);
    set_color(ctx, &colors.foreground, 0.12);
    ctx.fill().ok();

    let key_color = keys.map(|(color, brightness)| color_rgba(color, brightness / 100.0));
    let lit = keys.map_or(0.0, |(_, brightness)| brightness / 100.0);
    let (key_width, key_height, gap) = (18.0, 15.0, 3.0);
    for row in 0..rows as usize {
        for column in 0..columns as usize {
            let x = 13.0 + column as f64 * (key_width + gap);
            let y = 10.0 + row as f64 * (key_height + gap + 1.0);
            // A wide space bar in the last row
            if row == 5 && (5..10).contains(&column) {
                if column == 5 {
                    rounded_rect(ctx, x, y, 5.0 * key_width + 4.0 * gap, key_height, 3.0);
                } else {
                    continue;
                }
            } else {
                rounded_rect(ctx, x, y, key_width, key_height, 3.0);
            }
            set_color(ctx, &colors.foreground, 0.18);
            ctx.fill_preserve().ok();
            if let Some(color) = &key_color {
                set_color(ctx, color, 0.25 + 0.75 * lit);
                ctx.fill().ok();
            } else {
                ctx.new_path();
            }
        }
    }

    // Light bar
    let bar = light_bar.map(|(color, brightness)| color_rgba(color, brightness / 100.0));
    rounded_rect(ctx, 20.0, 140.0, 290.0, 6.0, 3.0);
    match &bar {
        Some(color) => set_color(ctx, color, 1.0),
        None => set_color(ctx, &colors.foreground, 0.15),
    }
    ctx.fill().ok();
}

/// The Aquaris: a box with a fan and an LED ring, connected to the laptop with two tubes.
pub fn draw_aquaris(
    ctx: &Context,
    width: f64,
    height: f64,
    connected: bool,
    pump_on: bool,
    led: Option<RGBA>,
    colors: &Colors,
) {
    let scale = (width / 300.0).min(height / 170.0);
    ctx.translate(
        (width - 300.0 * scale) / 2.0,
        (height - 170.0 * scale) / 2.0,
    );
    ctx.scale(scale, scale);

    // Tubes to the laptop
    let tube = if connected && pump_on {
        rgb(BLUE)
    } else {
        colors.foreground
    };
    ctx.set_line_cap(LineCap::Round);
    ctx.set_line_width(7.0);
    for (offset, y) in [(0.0, 70.0), (14.0, 100.0)] {
        ctx.new_path();
        ctx.move_to(150.0, y);
        ctx.curve_to(
            200.0 + offset,
            y,
            205.0 + offset,
            140.0,
            255.0,
            140.0 - offset,
        );
        set_color(ctx, &tube, if connected && pump_on { 0.9 } else { 0.3 });
        ctx.stroke().ok();
    }

    // Laptop edge
    rounded_rect(ctx, 250.0, 118.0, 50.0, 30.0, 5.0);
    set_color(ctx, &colors.foreground, 0.6);
    ctx.fill().ok();

    // Housing
    rounded_rect(ctx, 10.0, 10.0, 150.0, 150.0, 18.0);
    set_color(ctx, &colors.foreground, 0.85);
    ctx.fill().ok();

    // LED ring
    let (cx, cy) = (85.0, 85.0);
    ctx.new_path();
    ctx.arc(cx, cy, 58.0, 0.0, 2.0 * PI);
    match &led {
        Some(color) => set_color(ctx, color, 1.0),
        None => set_color(ctx, &colors.foreground, 0.4),
    }
    ctx.set_line_width(6.0);
    ctx.stroke().ok();

    // Fan
    ctx.new_path();
    ctx.arc(cx, cy, 52.0, 0.0, 2.0 * PI);
    set_color(ctx, &colors.foreground, 0.35);
    ctx.fill().ok();
    for blade in 0..7 {
        let angle = blade as f64 * 2.0 * PI / 7.0;
        ctx.new_path();
        ctx.move_to(cx, cy);
        ctx.arc(cx, cy, 46.0, angle, angle + 0.5);
        ctx.close_path();
        set_color(ctx, &colors.foreground, 0.7);
        ctx.fill().ok();
    }
    ctx.new_path();
    ctx.arc(cx, cy, 12.0, 0.0, 2.0 * PI);
    set_color(ctx, &colors.foreground, 0.9);
    ctx.fill().ok();
}
