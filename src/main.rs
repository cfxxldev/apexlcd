use std::{thread::sleep, time::Duration};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{Local, NaiveDateTime, Timelike};
use embedded_graphics::{
    framebuffer::{Framebuffer, buffer_size},
    pixelcolor::{BinaryColor, raw::{BigEndian, RawU1}},
    prelude::*,
    primitives::Rectangle,
};
use dbus::blocking::Connection;
use hidapi::HidApi;
use u8g2_fonts::{
    FontRenderer, fonts,
    types::{FontColor, HorizontalAlignment, VerticalPosition},
};

const VENDOR_ID: u16 = 0x1038; // SteelSeries
const PRODUCT_ID: u16 = 0x1610; // Apex Pro
const OLED_INTERFACE: i32 = 1;
const OLED_COMMAND: u8 = 0x61;

const WIDTH: usize = 128;
const HEIGHT: usize = 40;
const FRAME_SIZE: usize = buffer_size::<BinaryColor>(WIDTH, HEIGHT);
/// 1 bit per pixel, row by row, most significant bit on the left.
type Frame = Framebuffer<BinaryColor, RawU1, BigEndian, WIDTH, HEIGHT, FRAME_SIZE>;

/// Pause between two animation frames.
const ANIMATION_STEP: Duration = Duration::from_millis(30);

/// Shifts the image every minute to prevent burn-in: horizontally by 2 pixels across
/// 21 positions, vertically by 1 pixel (there is no room for more).
fn offset(now: NaiveDateTime) -> Point {
    let minutes = (now.hour() * 60 + now.minute()) as i32;
    Point::new(minutes * 2 % 21 - 10, minutes % 2)
}

/// Intermediate steps from `from` to `to` in single pixels, including `to`.
fn slide(from: i32, to: i32) -> impl Iterator<Item = i32> {
    let steps = (to - from).abs().max(1);
    (1..=steps).map(move |step| from + (to - from) * step / steps)
}

fn render(now: NaiveDateTime, offset: Point, colon: bool) -> Result<Frame> {
    let time = now.format("%H:%M").to_string();
    let date = now.format("%a %d.%m.%Y").to_string();

    let mut frame = Frame::new();
    for (font, text, baseline) in [
        (FontRenderer::new::<fonts::u8g2_font_logisoso28_tn>(), time, 28),
        (FontRenderer::new::<fonts::u8g2_font_6x10_tf>(), date, 38),
    ] {
        font.render_aligned(
            text.as_str(),
            Point::new(WIDTH as i32 / 2, baseline) + offset,
            VerticalPosition::Baseline,
            HorizontalAlignment::Center,
            FontColor::Transparent(BinaryColor::On),
            &mut frame,
        )
        .map_err(|e| anyhow!("Could not draw text: {e:?}"))?;
    }
    if !colon {
        // Erase the colon instead of drawing a space: the space is wider, so the digits would jump.
        let area = Rectangle::with_center(Point::new(WIDTH as i32 / 2, 15) + offset, Size::new(9, 17));
        frame.fill_solid(&area, BinaryColor::Off)?;
    }
    Ok(frame)
}

/// Command byte, image data, trailing zero byte.
fn report(frame: &Frame) -> [u8; FRAME_SIZE + 2] {
    let mut report = [0; FRAME_SIZE + 2];
    report[0] = OLED_COMMAND;
    report[1..=FRAME_SIZE].copy_from_slice(frame.data());
    report
}

/// If the lock service is unreachable (e.g. right after login), the screen counts as unlocked.
fn screen_locked(session_bus: &Connection) -> bool {
    session_bus
        .with_proxy("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver", Duration::from_secs(1))
        .method_call("org.freedesktop.ScreenSaver", "GetActive", ())
        .is_ok_and(|(active,): (bool,)| active)
}

fn main() -> Result<()> {
    let mut blink = false;
    let mut use_dbus = true;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--blink" => blink = true,
            "--no-dbus" => use_dbus = false,
            _ => bail!("Unknown argument: {arg}\nUsage: apexlcd [--blink] [--no-dbus]"),
        }
    }

    let session_bus = use_dbus
        .then(Connection::new_session)
        .transpose()
        .context("Cannot access the D-Bus session bus (use --no-dbus to run without it)")?;
    let api = HidApi::new()?;
    let keyboard = api
        .device_list()
        .find(|d| {
            d.vendor_id() == VENDOR_ID
                && d.product_id() == PRODUCT_ID
                && d.interface_number() == OLED_INTERFACE
        })
        .context("No SteelSeries Apex Pro found")?
        .open_device(&api)
        .context("Cannot access the keyboard (udev rule installed?)")?;

    // Check every second instead of sleeping until the next minute, so the clock is
    // correct right away after standby or a time change.
    let send = |frame: &Frame| {
        keyboard.send_feature_report(&report(frame)).context("Sending to the keyboard failed")
    };
    // Blinking shows the colon for the first half of each second.
    let tick = if blink { 500 } else { 1000 };
    let mut shown = None;
    let mut shown_x = None;
    loop {
        let now = Local::now().naive_local();
        let locked = session_bus.as_ref().is_some_and(screen_locked);
        let colon = !blink || locked || now.nanosecond() < 500_000_000;
        let wanted = Some((locked, now.date(), now.hour(), now.minute(), colon));
        if wanted != shown {
            if locked {
                // An empty image turns off all OLED pixels.
                send(&Frame::new())?;
                shown_x = None;
            } else {
                let target = offset(now);
                for x in slide(shown_x.unwrap_or(target.x), target.x) {
                    send(&render(now, Point::new(x, target.y), colon)?)?;
                    sleep(ANIMATION_STEP);
                }
                shown_x = Some(target.x);
            }
            shown = wanted;
        }
        // Sleep until the next tick boundary so that the blinking stays even.
        let elapsed = u64::from(Local::now().timestamp_subsec_millis()) % tick;
        sleep(Duration::from_millis(tick - elapsed));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use embedded_graphics::image::GetPixel;

    /// Preview without a keyboard: `cargo test -- --nocapture`
    #[test]
    fn report_matches_frame() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(20, 48, 0).unwrap();
        let frame = render(now, offset(now), true).unwrap();
        let on = |x: usize, y: usize| {
            frame.pixel(Point::new(x as i32, y as i32)) == Some(BinaryColor::On)
        };
        for y in 0..HEIGHT {
            println!("{}", (0..WIDTH).map(|x| if on(x, y) { '#' } else { '.' }).collect::<String>());
        }

        let report = report(&frame);
        assert_eq!(report.len(), 642); // Size according to the HID descriptor
        assert_eq!((report[0], report[641]), (0x61, 0));
        // Bit order: pixel (x, y) is in byte 1 + y*16 + x/8, MSB on the left.
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                assert_eq!(report[1 + y * 16 + x / 8] >> (7 - x % 8) & 1 == 1, on(x, y));
            }
        }
    }

    /// A whole week: the image moves every minute and never touches the edge.
    #[test]
    fn shifted_frame_is_never_clipped() {
        let start = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap().and_hms_opt(0, 0, 0).unwrap();
        for minute in 0..7 * 24 * 60 {
            let now = start + chrono::Duration::minutes(minute);
            let frame = render(now, offset(now), true).unwrap();
            let on = |x: usize, y: usize| {
                frame.pixel(Point::new(x as i32, y as i32)) == Some(BinaryColor::On)
            };
            // At offset 0 the bottom row must be free, at offset 1 the top row.
            let free_row = if offset(now).y == 0 { HEIGHT - 1 } else { 0 };
            assert!((0..WIDTH).all(|x| !on(x, free_row)), "{now}");
            assert!((0..HEIGHT).all(|y| !on(0, y) && !on(WIDTH - 1, y)), "{now}");
            assert_ne!(offset(now), offset(now + chrono::Duration::minutes(1)), "{now}");
        }
    }

    /// Hiding the colon removes exactly its two dots, at any time of day.
    #[test]
    fn hidden_colon_leaves_digits_untouched() {
        let start = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap().and_hms_opt(0, 0, 0).unwrap();
        for minute in 0..24 * 60 {
            let now = start + chrono::Duration::minutes(minute);
            let [with, without] = [true, false].map(|colon| render(now, offset(now), colon).unwrap());
            let erased: Vec<_> = (0..WIDTH as i32)
                .flat_map(|x| (0..HEIGHT as i32).map(move |y| Point::new(x, y)))
                .filter(|&p| with.pixel(p) != without.pixel(p))
                .collect();
            // The colon has 16 pixels and is 3 pixels wide.
            assert_eq!(erased.len(), 16, "{now}");
            assert_eq!(erased[15].x - erased[0].x, 2, "{now}");
        }
    }

    #[test]
    fn slide_moves_in_single_pixels_to_target() {
        assert_eq!(slide(3, 0).collect::<Vec<_>>(), [2, 1, 0]);
        assert_eq!(slide(-1, 1).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(slide(4, 4).collect::<Vec<_>>(), [4]);
    }
}
