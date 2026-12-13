//! M0 spike 4: the keyboard layer — actions, a keymap with contexts, and a ⌘K
//! palette that lists every action available where focus is, with its key.
//!
//! The rule from v1: one registry, one dispatcher, and
//! nothing reachable only by mouse. In gpui that registry is the action system
//! itself: a key, a palette row and a menu item all dispatch the same action,
//! and `Window::available_actions` already answers "what can I do here".
//!
//! Keys, as in v1: → / ← turn the page, Space starts and stops the voice,
//! ⌘K opens the palette (type to filter, ↑ ↓ to move, Enter to run, Esc or ⌘K
//! again to close).
//!
//! Run: `cargo run -p bl-app --example palette_spike --release`

use gpui::{
    Action, App, Bounds, Context, FocusHandle, Focusable, KeyBinding, KeyDownEvent, SharedString,
    Window, WindowBounds, WindowOptions, actions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

actions!(
    reader,
    [
        /// Next page
        NextPage,
        /// Previous page
        PreviousPage,
        /// Read aloud: start or stop
        ToggleVoice
    ]
);
actions!(app, [TogglePalette]);
actions!(palette, [Confirm, Cancel, SelectNext, SelectPrevious]);

/// The words a reader sees for an action. In the app this comes from the
/// es/en dictionary, keyed by action name.
fn label(action: &dyn Action) -> Option<&'static str> {
    Some(match action.name() {
        "reader::NextPage" => "Página siguiente",
        "reader::PreviousPage" => "Página anterior",
        "reader::ToggleVoice" => "Leer en voz alta",
        _ => return None,
    })
}

struct Palette {
    query: String,
    /// (label, key, action) for every action available when the palette opened.
    rows: Vec<(SharedString, SharedString, Box<dyn Action>)>,
    selected: usize,
}

impl Palette {
    fn visible(&self) -> Vec<usize> {
        let q = self.query.to_lowercase();
        (0..self.rows.len())
            .filter(|&i| self.rows[i].0.to_lowercase().contains(&q))
            .collect()
    }
}

struct Spike {
    reader_focus: FocusHandle,
    palette_focus: FocusHandle,
    palette: Option<Palette>,
    page: i32,
    voice: bool,
    log: Vec<String>,
}

impl Focusable for Spike {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.reader_focus.clone()
    }
}

impl Spike {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reader_focus = cx.focus_handle();
        window.focus(&reader_focus, cx);
        Self {
            reader_focus,
            palette_focus: cx.focus_handle(),
            palette: None,
            page: 1,
            voice: false,
            log: Vec::new(),
        }
    }

    fn note(&mut self, line: impl Into<String>, cx: &mut Context<Self>) {
        self.log.push(line.into());
        if self.log.len() > 8 {
            self.log.remove(0);
        }
        cx.notify();
    }

    fn next_page(&mut self, _: &NextPage, _: &mut Window, cx: &mut Context<Self>) {
        self.page += 1;
        self.note(format!("→ página {}", self.page), cx);
    }

    fn previous_page(&mut self, _: &PreviousPage, _: &mut Window, cx: &mut Context<Self>) {
        self.page = (self.page - 1).max(1);
        self.note(format!("← página {}", self.page), cx);
    }

    fn toggle_voice(&mut self, _: &ToggleVoice, _: &mut Window, cx: &mut Context<Self>) {
        self.voice = !self.voice;
        let state = if self.voice { "suena" } else { "parada" };
        self.note(format!("voz {state}"), cx);
    }

    fn toggle_palette(&mut self, _: &TogglePalette, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        // Asked while the reader holds focus, so the list is exactly what the
        // reader's context can run.
        let rows = window
            .available_actions(cx)
            .into_iter()
            .filter_map(|action| {
                let text = label(action.as_ref())?;
                let key = window
                    .highest_precedence_binding_for_action(action.as_ref())
                    .map(|b| {
                        b.keystrokes()
                            .iter()
                            .map(|k| k.display(cx.platform_info().os).to_string())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .unwrap_or_default();
                Some((text.into(), key.into(), action))
            })
            .collect();
        self.palette = Some(Palette {
            query: String::new(),
            rows,
            selected: 0,
        });
        window.focus(&self.palette_focus, cx);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        window.focus(&self.reader_focus, cx);
        cx.notify();
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<Self>) {
        self.close_palette(window, cx);
    }

    fn select(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.palette {
            let n = p.visible().len();
            if n > 0 {
                p.selected = (p.selected as isize + delta).rem_euclid(n as isize) as usize;
                cx.notify();
            }
        }
    }

    fn confirm(&mut self, _: &Confirm, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let Some(&row) = p.visible().get(p.selected) else {
            return;
        };
        let action = p.rows[row].2.boxed_clone();
        self.close_palette(window, cx);
        // The same dispatch a key press takes: from the reader's focus.
        window.dispatch_action(action, cx);
    }

    fn type_into_palette(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(p) = &mut self.palette else { return };
        let k = &event.keystroke;
        if k.modifiers.platform || k.modifiers.control {
            return;
        }
        if k.key == "backspace" {
            p.query.pop();
        } else if let Some(ch) = &k.key_char {
            if ch.chars().all(|c| !c.is_control()) {
                p.query.push_str(ch);
            }
        } else {
            return;
        }
        p.selected = 0;
        cx.notify();
    }
}

impl Render for Spike {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = self.palette.as_ref().map(|p| {
            let visible = p.visible();
            div()
                .key_context("Palette")
                .track_focus(&self.palette_focus)
                .on_action(cx.listener(Self::cancel))
                .on_action(cx.listener(Self::confirm))
                .on_action(cx.listener(|this, _: &SelectNext, _, cx| this.select(1, cx)))
                .on_action(cx.listener(|this, _: &SelectPrevious, _, cx| this.select(-1, cx)))
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    this.type_into_palette(e, cx)
                }))
                .absolute()
                .top(px(60.))
                .left(px(80.))
                .w(px(420.))
                .bg(rgb(0x26262a))
                .border_1()
                .border_color(rgb(0x3a3a40))
                .rounded_md()
                .shadow_lg()
                .p(px(8.))
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_color(rgb(0xe8e4da))
                        .child(if p.query.is_empty() {
                            "Escribe un comando…".to_string()
                        } else {
                            format!("{}▏", p.query)
                        }),
                )
                .children(visible.iter().enumerate().map(|(i, &row)| {
                    let (text, key, _) = &p.rows[row];
                    div()
                        .px(px(8.))
                        .py(px(5.))
                        .rounded_sm()
                        .flex()
                        .justify_between()
                        .when(i == p.selected, |d| d.bg(rgb(0x3a4a6b)))
                        .child(text.clone())
                        .child(div().text_color(rgb(0x9a968d)).child(key.clone()))
                }))
        });

        // The palette is a sibling of the reader, not a child: a key pressed in
        // the palette must never find the reader's bindings on its way up.
        // Only ⌘K lives on the shared root, so it works from both.
        div()
            .on_action(cx.listener(Self::toggle_palette))
            .size_full()
            .bg(rgb(0x1b1b1d))
            .text_color(rgb(0xe8e4da))
            .child(
                div()
                    .key_context("Reader")
                    .track_focus(&self.reader_focus)
                    .on_action(cx.listener(Self::next_page))
                    .on_action(cx.listener(Self::previous_page))
                    .on_action(cx.listener(Self::toggle_voice))
                    .size_full()
                    .p(px(32.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(20.)).child(format!(
                        "Página {} · voz {}",
                        self.page,
                        if self.voice { "sonando" } else { "parada" }
                    )))
                    .child(
                        div()
                            .text_color(rgb(0x9a968d))
                            .child("→ ← páginas · Espacio voz · ⌘K paleta"),
                    )
                    .children(self.log.iter().map(|l| div().text_size(px(13.)).child(l.clone()))),
            )
            .children(palette)
    }
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
            KeyBinding::new("right", NextPage, Some("Reader")),
            KeyBinding::new("left", PreviousPage, Some("Reader")),
            KeyBinding::new("space", ToggleVoice, Some("Reader")),
            KeyBinding::new("cmd-k", TogglePalette, None),
            KeyBinding::new("enter", Confirm, Some("Palette")),
            KeyBinding::new("escape", Cancel, Some("Palette")),
            KeyBinding::new("down", SelectNext, Some("Palette")),
            KeyBinding::new("up", SelectPrevious, Some("Palette")),
    ]);
}

fn main() {
    application().run(|cx: &mut App| {
        bind_keys(cx);
        let bounds = Bounds::centered(None, size(px(620.), px(420.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Spike::new(window, cx)),
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn open(cx: &mut TestAppContext) -> (gpui::Entity<Spike>, &mut gpui::VisualTestContext) {
        cx.update(bind_keys);
        cx.add_window_view(Spike::new)
    }

    #[gpui::test]
    fn keys_reach_the_reader(cx: &mut TestAppContext) {
        let (spike, cx) = open(cx);
        cx.simulate_keystrokes("right right left space");
        spike.read_with(cx, |s, _| {
            assert_eq!(s.page, 2);
            assert!(s.voice);
        });
    }

    #[gpui::test]
    fn palette_lists_the_reader_actions_with_their_keys(cx: &mut TestAppContext) {
        let (spike, cx) = open(cx);
        cx.simulate_keystrokes("cmd-k");
        spike.read_with(cx, |s, _| {
            let p = s.palette.as_ref().expect("palette open");
            let mut rows: Vec<_> = p
                .rows
                .iter()
                .map(|(l, k, _)| format!("{l} [{k}]"))
                .collect();
            rows.sort();
            assert_eq!(rows.len(), 3, "{rows:?}");
            assert!(rows.iter().all(|r| !r.ends_with("[]")), "every row has a key: {rows:?}");
        });
    }

    #[gpui::test]
    fn typing_filters_and_enter_runs_the_same_action(cx: &mut TestAppContext) {
        let (spike, cx) = open(cx);
        cx.simulate_keystrokes("cmd-k s i g");
        spike.read_with(cx, |s, _| {
            let p = s.palette.as_ref().unwrap();
            assert_eq!(p.query, "sig");
            assert_eq!(p.visible().len(), 1, "only «Página siguiente»");
        });
        cx.simulate_keystrokes("enter");
        spike.read_with(cx, |s, _| {
            assert!(s.palette.is_none(), "palette closes");
            assert_eq!(s.page, 2, "Enter ran NextPage");
        });
        // Focus went back to the reader: its keys work again.
        cx.simulate_keystrokes("right");
        spike.read_with(cx, |s, _| assert_eq!(s.page, 3));
    }

    #[gpui::test]
    fn palette_keys_do_not_leak_into_the_reader(cx: &mut TestAppContext) {
        let (spike, cx) = open(cx);
        cx.simulate_keystrokes("cmd-k right space escape");
        spike.read_with(cx, |s, _| {
            assert!(s.palette.is_none());
            assert_eq!(s.page, 1, "→ inside the palette must not turn the page");
            assert!(!s.voice, "space inside the palette must not start the voice");
        });
    }
}
