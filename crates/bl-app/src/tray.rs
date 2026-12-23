//! The menu-bar icon: show or hide the window from anywhere, and see what
//! the background work is doing (entities), so nothing runs out of sight.
//! gpui has no status items, so this uses `tray-icon`; its menu events are
//! read on a short timer on the main thread.

use std::time::Duration;

use gpui::{App, Global};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::entity_jobs::{EntityJobs, Phase};

/// Keeps the icon alive for the whole run.
struct Tray {
    _icon: TrayIcon,
}
impl Global for Tray {}

/// Puts the icon in the menu bar. Errors are logged: the app works without it.
pub fn install(entities: EntityJobs, cx: &mut App) {
    let status = MenuItem::new(status_text(&entities.snapshot().phase), false, None);
    let show = MenuItem::new("Mostrar ventana", true, None);
    let hide = MenuItem::new("Ocultar ventana", true, None);
    let quit = MenuItem::new("Salir", true, None);
    let menu = Menu::new();
    let appended = menu
        .append(&status)
        .and_then(|_| menu.append(&PredefinedMenuItem::separator()))
        .and_then(|_| menu.append(&show))
        .and_then(|_| menu.append(&hide))
        .and_then(|_| menu.append(&PredefinedMenuItem::separator()))
        .and_then(|_| menu.append(&quit));
    if let Err(e) = appended {
        eprintln!("tray menu: {e}");
        return;
    }
    let icon = match Icon::from_rgba(book_glyph(), GLYPH, GLYPH) {
        Ok(i) => i,
        Err(e) => return eprintln!("tray icon: {e}"),
    };
    let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("Book Learning");
    // A template image (drawn in the menu bar's own colour) exists only on macOS.
    #[cfg(target_os = "macos")]
    let tray = tray.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let tray = tray.with_icon(icon);
    let tray = tray.build();
    let tray = match tray {
        Ok(t) => t,
        Err(e) => return eprintln!("tray icon: {e}"),
    };
    cx.set_global(Tray { _icon: tray });

    let (show_id, hide_id, quit_id) = (show.id().clone(), hide.id().clone(), quit.id().clone());
    cx.spawn(async move |cx| {
        let mut shown = String::new();
        loop {
            cx.background_executor().timer(Duration::from_millis(200)).await;
            while let Ok(event) = MenuEvent::receiver().try_recv() {
                cx.update(|cx| {
                    if event.id == show_id {
                        cx.activate(true);
                    } else if event.id == hide_id {
                        cx.hide();
                    } else if event.id == quit_id {
                        cx.quit();
                    }
                });
            }
            let text = status_text(&entities.snapshot().phase);
            if text != shown {
                status.set_text(&text);
                shown = text;
            }
        }
    })
    .detach();
}

/// One line for the menu: what the entity worker is doing now.
pub fn status_text(phase: &Phase) -> String {
    match phase {
        Phase::Idle => "Entidades: en espera".into(),
        Phase::Downloading { done, total } if *total > 0 => format!(
            "Entidades: descargando el modelo, {}% ({} de {} MB)",
            done * 100 / total,
            done / 1_000_000,
            total / 1_000_000
        ),
        Phase::Downloading { done, .. } => format!("Entidades: descargando el modelo ({} MB)", done / 1_000_000),
        Phase::Working { title, book, books, chapter, of } => {
            format!("Entidades: «{}», libro {book}/{books}, cap. {chapter}/{of}", short(title, 40))
        }
        Phase::Writing { title, book, books, what } => {
            format!("Entidades: «{}», libro {book}/{books}, {what}", short(title, 40))
        }
        Phase::Done => "Entidades: todos los libros listos".into(),
        Phase::Failed(e) => format!("Entidades: error — {}", short(e, 60)),
    }
}

fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max - 1).collect();
    t.push('…');
    t
}

/// Side of the icon in pixels; macOS draws it at menu-bar height.
const GLYPH: u32 = 36;

/// An open book, black on transparent: a template image, so macOS tints it
/// for light and dark menu bars.
fn book_glyph() -> Vec<u8> {
    let n = GLYPH as i32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            // Pages rise toward the outer edges; a gap is the spine.
            let (dx, page) = if x < n / 2 - 1 { (n / 2 - 1 - x, true) } else if x > n / 2 { (x - n / 2, true) } else { (0, false) };
            let top = 11 - dx / 6;
            let inside = page && (3..n - 3).contains(&x) && y >= top && y <= 27 - dx / 8;
            if inside {
                let i = ((y * n + x) * 4) as usize;
                rgba[i + 3] = 255;
            }
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_phase_reads_as_one_line() {
        let w = Phase::Working { title: "El Arte de la Seducción".into(), book: 3, books: 10, chapter: 12, of: 40 };
        assert_eq!(status_text(&w), "Entidades: «El Arte de la Seducción», libro 3/10, cap. 12/40");
        assert_eq!(
            status_text(&Phase::Downloading { done: 151_000_000, total: 303_000_000 }),
            "Entidades: descargando el modelo, 49% (151 de 303 MB)"
        );
        assert_eq!(status_text(&Phase::Downloading { done: 5_000_000, total: 0 }), "Entidades: descargando el modelo (5 MB)");
        assert!(status_text(&Phase::Failed("x".repeat(100))).ends_with('…'));
    }

    #[test]
    fn the_glyph_has_two_pages_and_a_spine() {
        let g = book_glyph();
        let alpha = |x: u32, y: u32| g[((y * GLYPH + x) * 4 + 3) as usize];
        assert_eq!(alpha(8, 20), 255, "left page");
        assert_eq!(alpha(27, 20), 255, "right page");
        assert_eq!(alpha(GLYPH / 2, 20), 0, "spine");
        assert_eq!(alpha(1, 1), 0, "corner");
    }
}
