//! Settings: the few values the app lets the reader change. ↑ ↓ choose a row,
//! ← → change it (saved at once), Esc goes back. The theme row walks every
//! theme, built in and installed; Enter on «Editar tema» opens the editor,
//! and f opens the folder themes are installed in.

use std::{cell::RefCell, rc::Rc};

use bl_store::Store;
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, ScrollHandle, Window, actions, div, prelude::*, px,
};

use crate::{prefs, theme, theme::look};

actions!(settings, [SettingUp, SettingDown, SettingLess, SettingMore, SettingOpen, OpenThemesFolder, CloseSettings]);

pub struct SettingsClosed;
/// Asks the app for the theme editor.
pub struct OpenThemeEditor;

#[derive(Clone, Copy, PartialEq)]
enum Row {
    Goal,
    NewIdeas,
    Rate,
    /// Which theme is in use.
    Theme,
    /// Opens the theme editor.
    EditTheme,
    /// A plugin's switch, by its place in `plugins::ALL`.
    Plugin(usize),
}

fn rows() -> Vec<Row> {
    let mut r = vec![Row::Goal, Row::NewIdeas, Row::Rate, Row::Theme, Row::EditTheme];
    r.extend((0..crate::plugins::ALL.len()).map(Row::Plugin));
    r
}

pub struct SettingsView {
    focus: FocusHandle,
    store: Rc<RefCell<Store>>,
    selected: usize,
    /// Keeps the chosen row on screen as ↑ ↓ move past the window.
    scroll: ScrollHandle,
}

impl EventEmitter<SettingsClosed> for SettingsView {}
impl EventEmitter<OpenThemeEditor> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(store: Rc<RefCell<Store>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        SettingsView { focus, store, selected: 0, scroll: ScrollHandle::new() }
    }

    /// The row's value as shown.
    fn value(&self, row: Row) -> String {
        let st = self.store.borrow();
        match row {
            Row::Goal => format!("{} min", prefs::daily_goal_ms(&st) / 60_000),
            Row::NewIdeas => prefs::new_per_day(&st).to_string(),
            Row::Rate => format!("{:.1}×", prefs::tts_rate(&st)),
            Row::Theme => theme::current().name,
            Row::EditTheme => "Abrir".into(),
            Row::Plugin(i) => {
                if crate::plugins::on(&st, crate::plugins::ALL[i].id) { "Sí".into() } else { "No".into() }
            }
        }
    }

    /// One step of a row: 5 minutes, 5 ideas, a tenth of speed.
    fn change(&mut self, row: Row, dir: i64, cx: &mut Context<Self>) {
        let st = self.store.borrow();
        match row {
            Row::Goal => prefs::set_daily_goal_minutes(&st, prefs::daily_goal_ms(&st) / 60_000 + 5 * dir),
            Row::NewIdeas => prefs::set_new_per_day(&st, prefs::new_per_day(&st) as i64 + 5 * dir),
            Row::Rate => prefs::set_tts_rate(&st, prefs::tts_rate(&st) + 0.1 * dir as f32),
            Row::Theme => {
                let all = theme::catalog();
                let at = all.iter().position(|t| t.id == theme::current().id).unwrap_or(0) as i64;
                let next = (at + dir).rem_euclid(all.len() as i64) as usize;
                theme::choose(&all[next].id, &st, cx);
            }
            Row::EditTheme => {
                drop(st);
                cx.emit(OpenThemeEditor);
                return;
            }
            // Either arrow flips a switch.
            Row::Plugin(i) => {
                let id = crate::plugins::ALL[i].id;
                crate::plugins::set(&st, id, !crate::plugins::on(&st, id));
            }
        }
        cx.notify();
    }

    fn step(&mut self, d: isize, cx: &mut Context<Self>) {
        self.selected = (self.selected as isize + d).clamp(0, rows().len() as isize - 1) as usize;
        // The scrolled children are the title, then one per row.
        self.scroll.scroll_to_item(self.selected + 1);
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = rows();
        let first_plugin = all.iter().position(|r| matches!(r, Row::Plugin(_)));
        let problem = theme::current().problems.first().cloned();
        let cards = all.iter().enumerate().map(|(i, &row)| {
            let (label, help) = match row {
                Row::Goal => ("Meta diaria de lectura", "Los minutos con la voz sonando que cuentan para la racha."),
                Row::NewIdeas => ("Ideas nuevas al día", "Cuántas ideas sin responder nunca empiezan cada día; los repasos no tienen tope."),
                Row::Rate => ("Velocidad de la voz", "También se cambia leyendo, con < y >."),
                Row::Theme => ("Tema", "Colores, letra y tamaños de toda la app. Los temas instalados viven en la carpeta themes/ (f la abre)."),
                Row::EditTheme => ("Editar tema", "Cambia cada valor viendo el resultado. Un tema integrado se copia antes de cambiarlo."),
                Row::Plugin(k) => (crate::plugins::ALL[k].name, crate::plugins::ALL[k].about),
            };
            let title = if Some(i) == first_plugin {
                Some("Plugins")
            } else if row == Row::Theme {
                Some("Tema")
            } else {
                None
            };
            let heading = title.map(|t| div().mt(look().sp(14.0)).text_size(look().fs(13.0)).text_color(look().muted).child(t));
            let warning = (row == Row::Theme).then(|| problem.clone()).flatten().map(|p| {
                div().text_size(look().fs(13.0)).text_color(look().wrong).child(format!("⚠ {p}"))
            });
            let selected = i == self.selected;
            let button = |id: (&'static str, usize), glyph: &'static str| {
                div()
                    .id(id)
                    .w(px(36.0))
                    .h(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(look().r(6.0))
                    .border_1()
                    .border_color(look().rule)
                    .text_size(look().fs(16.0))
                    .text_color(look().text)
                    .cursor_pointer()
                    .hover(|d| d.bg(look().lift(look().card, 0.05)))
                    .child(glyph)
            };
            div().max_w(px(720.0)).flex().flex_col().gap(look().sp(8.0)).children(heading).child(div()
                .id(("setting", i))
                .flex()
                .items_center()
                .justify_between()
                .gap(look().sp(24.0))
                .p(look().sp(18.0))
                .rounded(look().r(8.0))
                .bg(look().card)
                .border_2()
                .border_color(if selected { look().accent } else { look().card })
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.selected = i;
                    cx.notify();
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .flex()
                        .flex_col()
                        .gap(look().sp(4.0))
                        .child(div().text_size(look().fs(16.0)).text_color(look().text).child(label))
                        .child(div().text_size(look().fs(13.0)).text_color(look().muted).child(help))
                        .children(warning),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(look().sp(12.0))
                        .child(button(("less", i), "−").on_click(cx.listener(move |v, _, _, cx| v.change(row, -1, cx))))
                        .child(div().min_w(px(72.0)).text_center().text_size(look().fs(18.0)).text_color(look().text).child(self.value(row)))
                        .child(button(("more", i), "+").on_click(cx.listener(move |v, _, _, cx| v.change(row, 1, cx)))),
                ))
        });
        div()
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &SettingUp, _, cx| v.step(-1, cx)))
            .on_action(cx.listener(|v, _: &SettingDown, _, cx| v.step(1, cx)))
            .on_action(cx.listener(|v, _: &SettingLess, _, cx| v.change(rows()[v.selected], -1, cx)))
            .on_action(cx.listener(|v, _: &SettingMore, _, cx| v.change(rows()[v.selected], 1, cx)))
            .on_action(cx.listener(|v, _: &SettingOpen, _, cx| {
                if rows()[v.selected] == Row::EditTheme {
                    cx.emit(OpenThemeEditor);
                }
            }))
            .on_action(cx.listener(|_, _: &OpenThemesFolder, _, _| {
                if let Some(dir) = theme::themes_dir() {
                    let _ = std::process::Command::new("open").arg(dir).spawn();
                }
            }))
            .on_action(cx.listener(|_, _: &CloseSettings, _, cx| cx.emit(SettingsClosed)))
            .size_full()
            .bg(look().page)
            .id("settings-scroll")
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(look().sp(48.0))
            .py(look().sp(32.0))
            .flex()
            .flex_col()
            .gap(look().sp(14.0))
            .child(div().text_size(look().fs(24.0)).text_color(look().text).child("Ajustes"))
            .children(cards)
            .child(
                div()
                    .text_size(look().fs(12.0))
                    .text_color(look().muted)
                    .child("↑ ↓ elegir · ← → cambiar (se guarda al momento) · Enter abrir el editor de tema · f carpeta de temas · Esc volver"),
            )
    }
}

#[cfg(test)]
impl SettingsView {
    pub fn shown(&self, i: usize) -> String {
        self.value(rows()[i])
    }
}
