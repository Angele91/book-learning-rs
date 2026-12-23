//! The theme editor: every value of the theme in use, changed with the keys
//! and seen at once, since the whole app is drawn with it.
//!
//! Keys: ↑ ↓ choose a value, ← → change it (with Shift, five steps), Tab
//! picks which part of a colour the arrows move (hue, saturation, light,
//! opacity), # or h types a colour as hex, z undoes, Esc goes back to
//! Settings.
//!
//! A change is saved a moment after the last key, to the theme's own file
//! (only what differs from its base). A built-in theme is never written: the
//! first change makes an installed copy, `<id>-mio`, and edits that.

use std::{cell::RefCell, rc::Rc, time::Duration};

use bl_store::Store;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, Hsla, Rgba, ScrollHandle, SharedString, Task, Window,
    actions, div, prelude::*, px, relative,
};

use crate::{
    answer_box::AnswerBox,
    theme::{self, Group, Kind, TOKENS, Theme, Val, look},
};

actions!(
    theme_editor,
    [
        EditUp,
        EditDown,
        EditLess,
        EditMore,
        EditLessMany,
        EditMoreMany,
        EditChannel,
        EditHex,
        EditUndo,
        HexSubmit,
        HexCancel,
        CloseEditor
    ]
);

pub struct EditorClosed;

/// How long after the last key a change is written.
const SAVE_AFTER: Duration = Duration::from_millis(300);
const CHANNELS: [&str; 4] = ["tono", "saturación", "luz", "opacidad"];
/// Fonts to offer besides the ones bundled and the theme's own: the system's.
#[cfg(target_os = "macos")]
const SYSTEM_FAMILIES: &[&str] = &[
    "Georgia",
    "Iowan Old Style",
    "Palatino",
    "Charter",
    "Baskerville",
    "Helvetica Neue",
    "Avenir Next",
    "Menlo",
];
#[cfg(target_os = "windows")]
const SYSTEM_FAMILIES: &[&str] =
    &["Georgia", "Cambria", "Constantia", "Palatino Linotype", "Segoe UI", "Calibri", "Verdana", "Consolas"];
/// What most distributions install; none is guaranteed.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const SYSTEM_FAMILIES: &[&str] =
    &["DejaVu Serif", "DejaVu Sans", "DejaVu Sans Mono", "Liberation Serif", "Liberation Sans"];

/// What undo brings back: the values, never which theme or file.
#[derive(Clone, PartialEq)]
struct Values {
    look: theme::Look,
    reader_font: String,
    justify: bool,
    ui_font: String,
}

impl Values {
    fn of(t: &Theme) -> Values {
        Values { look: t.look, reader_font: t.reader_font.clone(), justify: t.justify, ui_font: t.ui_font.clone() }
    }

    fn put(self, t: &mut Theme) {
        t.look = self.look;
        t.reader_font = self.reader_font;
        t.justify = self.justify;
        t.ui_font = self.ui_font;
    }
}

pub struct ThemeEditor {
    focus: FocusHandle,
    store: Rc<RefCell<Store>>,
    /// The theme as edited (and shown: it is the one in use).
    theme: Theme,
    selected: usize,
    /// Which part of a colour ← → move, by its place in [`CHANNELS`].
    channel: usize,
    undo: Vec<Values>,
    /// Open while a colour is typed as hex.
    hex: Option<Entity<AnswerBox>>,
    scroll: ScrollHandle,
    /// A change not yet written.
    dirty: bool,
    status: Option<String>,
    _save: Option<Task<()>>,
}

impl EventEmitter<EditorClosed> for ThemeEditor {}

impl Focusable for ThemeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl ThemeEditor {
    pub fn new(store: Rc<RefCell<Store>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        ThemeEditor {
            focus,
            store,
            theme: theme::current(),
            selected: 0,
            channel: 0,
            undo: Vec::new(),
            hex: None,
            scroll: ScrollHandle::new(),
            dirty: false,
            status: None,
            _save: None,
        }
    }

    fn step(&mut self, d: isize, cx: &mut Context<Self>) {
        self.selected = (self.selected as isize + d).clamp(0, TOKENS.len() as isize - 1) as usize;
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    /// Puts `v` in the selected token, shows it and saves it soon.
    fn put(&mut self, v: Val, cx: &mut Context<Self>) {
        let before = Values::of(&self.theme);
        if !self.theme.set(&TOKENS[self.selected], v) || Values::of(&self.theme) == before {
            return;
        }
        self.undo.push(before);
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        theme::activate(self.theme.clone(), cx);
        self.dirty = true;
        self._save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |ed, cx| ed.save(cx));
        }));
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let copying = self.theme.is_builtin();
        let result = theme::save(self.theme.clone(), &self.store.borrow(), cx);
        self.status = Some(match result {
            Ok(saved) => {
                let file = saved.dir.as_ref().map(|d| d.join("theme.json").display().to_string()).unwrap_or_default();
                let note = if copying { format!("Copiado a «{}». ", saved.name) } else { String::new() };
                // Keep what was being edited: the file may round a value.
                let values = Values::of(&self.theme);
                self.theme = saved;
                values.put(&mut self.theme);
                format!("{note}Guardado en {file}")
            }
            Err(e) => format!("No se pudo guardar: {e}"),
        });
        cx.notify();
    }

    /// One step of the selected value; `steps` is ±1 or ±5.
    fn nudge(&mut self, steps: i32, cx: &mut Context<Self>) {
        let token = TOKENS[self.selected];
        let v = match (token.kind, self.theme.get(&token)) {
            (Kind::Color, Val::Color(c)) => Val::Color(nudge_color(c, self.channel, steps as f32)),
            (Kind::Num { min, max, step }, Val::Num(n)) => Val::Num(nudge_num(n, min, max, step, steps as f32)),
            (Kind::Switch, Val::Switch(b)) => Val::Switch(!b),
            (Kind::Font, Val::Font(f)) => Val::Font(next_font(token.group, &f, steps.signum(), &self.theme)),
            _ => return,
        };
        self.put(v, cx);
    }

    fn next_channel(&mut self, cx: &mut Context<Self>) {
        self.channel = (self.channel + 1) % CHANNELS.len();
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = self.undo.pop() {
            v.put(&mut self.theme);
            self.changed(cx);
        }
    }

    fn open_hex(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let token = TOKENS[self.selected];
        let Val::Color(c) = self.theme.get(&token) else { return };
        let input = cx.new(|cx| {
            let mut b = AnswerBox::new("#rrggbb", cx);
            b.set(&theme::color_hex(c), cx);
            b
        });
        window.focus(&input.focus_handle(cx), cx);
        self.hex = Some(input);
        cx.notify();
    }

    fn close_hex(&mut self, submit: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.hex.take() else { return };
        window.focus(&self.focus, cx);
        if submit {
            let text = input.read(cx).content.trim().to_string();
            let text = if text.starts_with('#') { text } else { format!("#{text}") };
            match Rgba::try_from(text.as_str()) {
                Ok(c) => self.put(Val::Color(c), cx),
                Err(_) => self.status = Some(format!("«{text}» no es un color: usa #rrggbb o #rrggbbaa")),
            }
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.save(cx);
        cx.emit(EditorClosed);
    }

    fn shown(&self, i: usize) -> (String, Option<Rgba>) {
        let token = TOKENS[i];
        match self.theme.get(&token) {
            Val::Color(c) => {
                let h: Hsla = c.into();
                let detail = if i == self.selected {
                    let parts = [
                        format!("{:.0}°", h.h * 360.0),
                        format!("{:.0} %", h.s * 100.0),
                        format!("{:.0} %", h.l * 100.0),
                        format!("{:.0} %", h.a * 100.0),
                    ];
                    let mut s = String::new();
                    for (k, (name, v)) in CHANNELS.iter().zip(parts).enumerate() {
                        if k > 0 {
                            s.push_str(" · ");
                        }
                        if k == self.channel {
                            s.push_str(&format!("[{name} {v}]"));
                        } else {
                            s.push_str(&format!("{name} {v}"));
                        }
                    }
                    format!("{}   {s}", theme::color_hex(c))
                } else {
                    theme::color_hex(c)
                };
                (detail, Some(c))
            }
            Val::Num(n) => {
                let text = match token.key {
                    "text_scale" | "spacing" | "corners" => format!("{n:.2}×"),
                    "line_height" => format!("{n:.2}"),
                    _ => format!("{n:.0} px"),
                };
                (text, None)
            }
            Val::Switch(b) => ((if b { "Sí" } else { "No" }).into(), None),
            Val::Font(f) => (if f.is_empty() { "La del sistema".into() } else { first_family(&f) }, None),
        }
    }

    fn preview(&self) -> impl IntoElement {
        let l = look();
        let family = first_family(&self.theme.reader_font);
        let page = div()
            .flex()
            .flex_col()
            .gap(px(l.font_size * 0.5))
            .bg(l.page)
            .border_1()
            .border_color(l.rule)
            .rounded(l.r(8.0))
            .px(px(l.margin_side * 0.5))
            .pt(px(l.margin_top * 0.5))
            .pb(px(l.margin_bottom * 0.35))
            .font_family(SharedString::from(family))
            .text_size(px(l.font_size * 0.8))
            .line_height(relative(l.line_height))
            .text_color(l.text)
            .child(div().child("Lo que se lee con la voz se queda cuando, más tarde, se intenta recordar."))
            .child(div().bg(l.ideas.alpha(0.28)).child("Una idea guardada se ve así en la página."))
            .child(div().text_size(px(12.0)).text_color(l.muted).flex().justify_center().child("12"));
        let chip = |text: &'static str, fg: Rgba, bg: Rgba, border: Rgba| {
            div()
                .px(l.sp(12.0))
                .py(l.sp(6.0))
                .rounded(l.r(8.0))
                .border_1()
                .border_color(border)
                .bg(bg)
                .text_color(fg)
                .text_size(l.fs(13.0))
                .child(text)
        };
        let card = div()
            .flex()
            .flex_col()
            .gap(l.sp(10.0))
            .p(l.sp(16.0))
            .rounded(l.r(8.0))
            .bg(l.card)
            .child(div().text_size(l.fs(17.0)).text_color(l.text).child("Una tarjeta"))
            .child(div().text_size(l.fs(13.0)).text_color(l.muted).child("Texto tenue, de ayuda, debajo del título."))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(l.sp(8.0))
                    .child(chip("Seguir leyendo", l.page, l.accent, l.accent))
                    .child(chip("Estudiar", l.text, l.card, l.rule))
                    .child(chip("3 ideas", l.ideas, l.ideas.alpha(0.14), l.ideas))
                    .child(chip("Hecho", l.done, l.done.alpha(0.12), l.done)),
            )
            .child(
                div()
                    .flex()
                    .gap(l.sp(8.0))
                    .child(chip("Acierto", l.text, l.right.alpha(0.12), l.right))
                    .child(chip("Fallo", l.text, l.wrong.alpha(0.12), l.wrong))
                    .child(chip("Realce", l.text, l.lift(l.card, 0.08), l.rule_strong)),
            )
            .child(
                div()
                    .h(px(6.0))
                    .rounded_full()
                    .bg(l.track)
                    .child(div().h_full().w(relative(0.6)).rounded_full().bg(l.accent)),
            )
            .child(
                div()
                    .p(l.sp(10.0))
                    .rounded(l.r(6.0))
                    .bg(l.sunken)
                    .border_1()
                    .border_color(l.rule)
                    .text_size(l.fs(13.0))
                    .text_color(l.faint)
                    .child("Un campo vacío…"),
            )
            .child(
                div()
                    .p(l.sp(10.0))
                    .rounded(l.r(6.0))
                    .bg(l.raised)
                    .border_1()
                    .border_color(l.rule_strong)
                    .text_size(l.fs(12.0))
                    .text_color(l.text)
                    .child("Una ventana flotante"),
            )
            .child(div().h(px(8.0)).rounded_full().bg(l.plank));
        div().w(px(440.0)).flex_none().flex().flex_col().gap(l.sp(14.0)).child(page).child(card)
    }
}

impl Render for ThemeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let l = look();
        let mut last_group = None;
        let rows = (0..TOKENS.len()).map(|i| {
            let token = TOKENS[i];
            let heading = (last_group != Some(token.group)).then(|| {
                div().mt(l.sp(14.0)).text_size(l.fs(13.0)).text_color(l.muted).child(token.group.label())
            });
            last_group = Some(token.group);
            let (value, swatch) = self.shown(i);
            let selected = i == self.selected;
            div().flex().flex_col().gap(l.sp(6.0)).children(heading).child(
                div()
                    .id(("token", i))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(l.sp(16.0))
                    .px(l.sp(14.0))
                    .py(l.sp(10.0))
                    .rounded(l.r(8.0))
                    .bg(l.card)
                    .border_2()
                    .border_color(if selected { l.accent } else { l.card })
                    .cursor_pointer()
                    .on_click(cx.listener(move |ed, _, _, cx| {
                        ed.selected = i;
                        cx.notify();
                    }))
                    .child(div().text_size(l.fs(15.0)).text_color(l.text).child(token.label))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(l.sp(10.0))
                            .child(div().text_size(l.fs(13.0)).text_color(l.muted).child(value))
                            .children(swatch.map(|c| {
                                div().w(px(22.0)).h(px(22.0)).rounded(l.r(4.0)).border_1().border_color(l.rule_strong).bg(c)
                            })),
                    ),
            )
        });
        let where_ = match &self.theme.dir {
            Some(d) => format!("Archivo: {}", d.join("theme.json").display()),
            None => "Tema integrado: el primer cambio crea una copia tuya.".into(),
        };
        let hex = self.hex.clone().map(|input| {
            div()
                .key_context("HexInput")
                .on_action(cx.listener(|ed, _: &HexSubmit, window, cx| ed.close_hex(true, window, cx)))
                .on_action(cx.listener(|ed, _: &HexCancel, window, cx| ed.close_hex(false, window, cx)))
                .flex()
                .flex_col()
                .gap(l.sp(6.0))
                .child(div().text_size(l.fs(13.0)).text_color(l.muted).child("Escribe el color (Enter lo pone, Esc cancela):"))
                .child(input)
        });
        div()
            // While a hex is typed, letters are text, not keys.
            .key_context(if self.hex.is_some() { "ThemeEditorTyping" } else { "ThemeEditor" })
            .track_focus(&self.focus)
            .on_action(cx.listener(|ed, _: &EditUp, _, cx| ed.step(-1, cx)))
            .on_action(cx.listener(|ed, _: &EditDown, _, cx| ed.step(1, cx)))
            .on_action(cx.listener(|ed, _: &EditLess, _, cx| ed.nudge(-1, cx)))
            .on_action(cx.listener(|ed, _: &EditMore, _, cx| ed.nudge(1, cx)))
            .on_action(cx.listener(|ed, _: &EditLessMany, _, cx| ed.nudge(-5, cx)))
            .on_action(cx.listener(|ed, _: &EditMoreMany, _, cx| ed.nudge(5, cx)))
            .on_action(cx.listener(|ed, _: &EditChannel, _, cx| ed.next_channel(cx)))
            .on_action(cx.listener(|ed, _: &EditHex, window, cx| ed.open_hex(window, cx)))
            .on_action(cx.listener(|ed, _: &EditUndo, _, cx| ed.undo(cx)))
            .on_action(cx.listener(|ed, _: &CloseEditor, _, cx| ed.close(cx)))
            .size_full()
            .bg(l.page)
            .px(l.sp(48.0))
            .py(l.sp(32.0))
            .flex()
            .flex_col()
            .gap(l.sp(12.0))
            .child(div().text_size(l.fs(24.0)).text_color(l.text).child(format!("Editar tema: {}", self.theme.name)))
            .child(div().text_size(l.fs(12.0)).text_color(l.muted).child(where_))
            .children(self.status.clone().map(|s| div().text_size(l.fs(12.0)).text_color(l.accent).child(s)))
            .children(hex)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .gap(l.sp(32.0))
                    .child(
                        div()
                            .id("tokens")
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .flex()
                            .flex_col()
                            .gap(l.sp(6.0))
                            .children(rows),
                    )
                    .child(self.preview()),
            )
            .child(div().text_size(l.fs(12.0)).text_color(l.muted).child(
                "↑ ↓ elegir · ← → cambiar (Shift: ×5) · Tab parte del color · # o h escribir color · z deshacer · Esc volver",
            ))
    }
}

/// `c` moved `steps` along a part of it: hue 2° a step, the rest 2 %.
fn nudge_color(c: Rgba, channel: usize, steps: f32) -> Rgba {
    let mut h: Hsla = c.into();
    match channel {
        0 => h.h = (h.h + steps * 2.0 / 360.0).rem_euclid(1.0),
        1 => h.s = (h.s + steps * 0.02).clamp(0.0, 1.0),
        2 => h.l = (h.l + steps * 0.02).clamp(0.0, 1.0),
        _ => h.a = (h.a + steps * 0.02).clamp(0.0, 1.0),
    }
    h.to_rgb()
}

fn nudge_num(n: f32, min: f32, max: f32, step: f32, steps: f32) -> f32 {
    (((n + step * steps) / step).round() * step).clamp(min, max)
}

/// The first family a CSS `font-family` names, unquoted.
fn first_family(css: &str) -> String {
    css.split(',').next().unwrap_or("").trim().trim_matches(|c| c == '\'' || c == '"').to_string()
}

/// The fonts on offer: the bundled ones, the theme's own, then macOS's.
fn families(theme: &Theme) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let bundled = crate::book::BUNDLED_FONTS.iter().filter_map(|b| crate::fonts::family_of(b));
    let shipped = theme.fonts.iter().filter_map(|p| theme::font_bytes(p)).filter_map(|b| crate::fonts::family_of(&b));
    for f in bundled.chain(shipped).chain(SYSTEM_FAMILIES.iter().map(|s| s.to_string())) {
        if !out.contains(&f) {
            out.push(f);
        }
    }
    out
}

/// The font after (or before) `current`. The book's is written as CSS with
/// a fallback; the interface's is a family, or empty for the system's.
fn next_font(group: Group, current: &str, dir: i32, theme: &Theme) -> String {
    let mut choices: Vec<String> = families(theme);
    if group == Group::Ui {
        choices.insert(0, String::new());
    }
    let now = first_family(current);
    let at = choices.iter().position(|f| *f == now);
    let next = match at {
        Some(i) => (i as i32 + dir).rem_euclid(choices.len() as i32) as usize,
        None => 0,
    };
    let f = &choices[next];
    match group {
        Group::Reader => format!("'{f}', serif"),
        _ => f.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_colour_moves_along_the_chosen_part_only() {
        let c = Rgba { r: 0.42, g: 0.55, b: 0.78, a: 1.0 };
        let before: Hsla = c.into();
        let lighter: Hsla = nudge_color(c, 2, 5.0).into();
        assert!((lighter.l - before.l - 0.1).abs() < 0.01);
        assert!((lighter.h - before.h).abs() < 0.01);
        let turned: Hsla = nudge_color(c, 0, 1.0).into();
        assert!((turned.h - before.h - 2.0 / 360.0).abs() < 0.005);
        let faded = nudge_color(c, 3, -5.0);
        assert!((faded.a - 0.9).abs() < 0.01);
        assert_eq!(nudge_color(c, 2, 100.0), Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, "light stops at white");
    }

    #[test]
    fn a_number_moves_by_its_step_and_stays_in_range() {
        assert_eq!(nudge_num(25.0, 12.0, 48.0, 1.0, 1.0), 26.0);
        assert_eq!(nudge_num(47.0, 12.0, 48.0, 1.0, 5.0), 48.0);
        assert!((nudge_num(1.48, 1.0, 2.4, 0.02, -1.0) - 1.46).abs() < 1e-4);
        assert_eq!(nudge_num(0.0, 0.0, 2.5, 0.25, -1.0), 0.0);
    }

    #[test]
    fn fonts_cycle_and_the_interface_can_go_back_to_the_system() {
        let t = Theme::dark();
        let all = families(&t);
        assert_eq!(all[0], "Atkinson Hyperlegible", "the bundled font comes first");
        let next = next_font(Group::Reader, &t.reader_font, 1, &t);
        assert_eq!(next, format!("'{}', serif", all[1]));
        assert_eq!(next_font(Group::Reader, &next, -1, &t), format!("'{}', serif", all[0]));
        assert_eq!(next_font(Group::Ui, "", 1, &t), all[0]);
        assert_eq!(next_font(Group::Ui, &all[0], -1, &t), "", "back to the system's");
    }
}
