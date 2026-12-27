use std::{thread::sleep, time::Duration};

use anyhow::{Context, Result, anyhow};
use chrono::{Datelike, Local, NaiveDateTime, Timelike};
use embedded_graphics::{
    framebuffer::{Framebuffer, buffer_size},
    pixelcolor::{BinaryColor, raw::{BigEndian, RawU1}},
    prelude::*,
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
/// 1 Bit pro Pixel, zeilenweise, höchstwertiges Bit links.
type Frame = Framebuffer<BinaryColor, RawU1, BigEndian, WIDTH, HEIGHT, FRAME_SIZE>;

/// Pause zwischen zwei Animationsbildern.
const ANIMATION_STEP: Duration = Duration::from_millis(30);

const WEEKDAYS: [&str; 7] = ["Mo", "Di", "Mi", "Do", "Fr", "Sa", "So"];

/// Verschiebt das Bild jede Minute gegen Einbrennen: waagerecht um 2 Pixel über
/// 21 Positionen, senkrecht um 1 Pixel (mehr Platz ist nicht).
fn offset(now: NaiveDateTime) -> Point {
    let minutes = (now.hour() * 60 + now.minute()) as i32;
    Point::new(minutes * 2 % 21 - 10, minutes % 2)
}

/// Zwischenschritte von `from` nach `to` in Einzelpixeln, `to` eingeschlossen.
fn slide(from: i32, to: i32) -> impl Iterator<Item = i32> {
    let steps = (to - from).abs().max(1);
    (1..=steps).map(move |step| from + (to - from) * step / steps)
}

fn render(now: NaiveDateTime, offset: Point) -> Result<Frame> {
    let time = now.format("%H:%M").to_string();
    let weekday = WEEKDAYS[now.weekday().num_days_from_monday() as usize];
    let date = format!("{weekday} {}", now.format("%d.%m.%Y"));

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
        .map_err(|e| anyhow!("Text konnte nicht gezeichnet werden: {e:?}"))?;
    }
    Ok(frame)
}

/// Kommando-Byte, Bilddaten, abschließendes Null-Byte.
fn report(frame: &Frame) -> [u8; FRAME_SIZE + 2] {
    let mut report = [0; FRAME_SIZE + 2];
    report[0] = OLED_COMMAND;
    report[1..=FRAME_SIZE].copy_from_slice(frame.data());
    report
}

/// Ohne erreichbaren Sperrdienst (z. B. kurz nach dem Anmelden) gilt der Bildschirm als entsperrt.
fn screen_locked(session_bus: &Connection) -> bool {
    session_bus
        .with_proxy("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver", Duration::from_secs(1))
        .method_call("org.freedesktop.ScreenSaver", "GetActive", ())
        .is_ok_and(|(active,): (bool,)| active)
}

fn main() -> Result<()> {
    let session_bus = Connection::new_session().context("Kein Zugriff auf den Session-D-Bus")?;
    let api = HidApi::new()?;
    let keyboard = api
        .device_list()
        .find(|d| {
            d.vendor_id() == VENDOR_ID
                && d.product_id() == PRODUCT_ID
                && d.interface_number() == OLED_INTERFACE
        })
        .context("Keine SteelSeries Apex Pro gefunden")?
        .open_device(&api)
        .context("Kein Zugriff auf die Tastatur (udev-Regel installiert?)")?;

    // Sekündlich prüfen statt bis zur nächsten Minute zu schlafen, damit die Uhr
    // auch nach Standby oder Zeitumstellung sofort stimmt.
    let send = |frame: &Frame| {
        keyboard.send_feature_report(&report(frame)).context("Senden an die Tastatur fehlgeschlagen")
    };
    let mut shown = None;
    let mut shown_x = None;
    loop {
        let now = Local::now().naive_local();
        let locked = screen_locked(&session_bus);
        let wanted = Some((locked, now.date(), now.hour(), now.minute()));
        if wanted != shown {
            if locked {
                // Ein leeres Bild schaltet beim OLED alle Pixel ab.
                send(&Frame::new())?;
                shown_x = None;
            } else {
                let target = offset(now);
                for x in slide(shown_x.unwrap_or(target.x), target.x) {
                    send(&render(now, Point::new(x, target.y))?)?;
                    sleep(ANIMATION_STEP);
                }
                shown_x = Some(target.x);
            }
            shown = wanted;
        }
        sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;
    use embedded_graphics::image::GetPixel;

    /// Vorschau ohne Tastatur: `cargo test -- --nocapture`
    #[test]
    fn report_matches_frame() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(20, 48, 0).unwrap();
        let frame = render(now, offset(now)).unwrap();
        let on = |x: usize, y: usize| {
            frame.pixel(Point::new(x as i32, y as i32)) == Some(BinaryColor::On)
        };
        for y in 0..HEIGHT {
            println!("{}", (0..WIDTH).map(|x| if on(x, y) { '#' } else { '.' }).collect::<String>());
        }

        let report = report(&frame);
        assert_eq!(report.len(), 642); // Größe laut HID-Deskriptor
        assert_eq!((report[0], report[641]), (0x61, 0));
        // Bit-Reihenfolge: Pixel (x, y) liegt in Byte 1 + y*16 + x/8, MSB links.
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                assert_eq!(report[1 + y * 16 + x / 8] >> (7 - x % 8) & 1 == 1, on(x, y));
            }
        }
    }

    /// Eine ganze Woche: Das Bild wandert jede Minute und stößt nie an den Rand.
    #[test]
    fn shifted_frame_is_never_clipped() {
        let start = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap().and_hms_opt(0, 0, 0).unwrap();
        for minute in 0..7 * 24 * 60 {
            let now = start + chrono::Duration::minutes(minute);
            let frame = render(now, offset(now)).unwrap();
            let on = |x: usize, y: usize| {
                frame.pixel(Point::new(x as i32, y as i32)) == Some(BinaryColor::On)
            };
            // Bei Versatz 0 muss die unterste, bei Versatz 1 die oberste Zeile frei sein.
            let free_row = if offset(now).y == 0 { HEIGHT - 1 } else { 0 };
            assert!((0..WIDTH).all(|x| !on(x, free_row)), "{now}");
            assert!((0..HEIGHT).all(|y| !on(0, y) && !on(WIDTH - 1, y)), "{now}");
            assert_ne!(offset(now), offset(now + chrono::Duration::minutes(1)), "{now}");
        }
    }

    #[test]
    fn slide_moves_in_single_pixels_to_target() {
        assert_eq!(slide(3, 0).collect::<Vec<_>>(), [2, 1, 0]);
        assert_eq!(slide(-1, 1).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(slide(4, 4).collect::<Vec<_>>(), [4]);
    }
}
