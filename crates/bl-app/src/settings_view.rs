//! Settings: the few values the app lets the reader change. ↑ ↓ choose a row,
//! ← → change it (saved at once), Esc goes back. The theme row walks every
//! theme, built in and installed; Enter on «Editar tema» opens the editor,
//! and f opens the folder themes are installed in. «Tipos de entidad» lists
//! the kinds the reader added for the entities map: Enter on «Añadir un
//! tipo» writes a new one, ⌫ on one takes it away; either makes the books be
//! processed again in the background. «Clave de Fish Audio» says how to get
//! one; Enter takes it pasted (⌘V) into the Keychain, `o` opens Fish's page
//! and ⌫ takes the key away. Enter on «Wikcionario» downloads the offline
//! dictionary, or deletes it when it is there. «Reglas de los ejercicios» lists what the next
//! exercises follow (notes left with `n` and reasons given with `x`); ⌫
//! takes one away.

use std::{cell::RefCell, path::PathBuf, rc::Rc};

use bl_core::dictionary::Source;
use bl_store::Store;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, Window, actions, div, prelude::*, px,
};

use crate::answer_box::AnswerBox;

use crate::{prefs, reader::DICTIONARY_LANGUAGE, theme, theme::look, wiktionary};

actions!(
    settings,
    [
        SettingUp,
        SettingDown,
        SettingLess,
        SettingMore,
        SettingOpen,
        SettingDelete,
        SettingGuide,
        OpenThemesFolder,
        CloseSettings,
        SaveKind,
        CancelKind
    ]
);

pub struct SettingsClosed;
/// Asks the app for the theme editor.
pub struct OpenThemeEditor;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Row {
    Goal,
    NewIdeas,
    Rate,
    Volume,
    /// The Fish Audio key, with how to get one.
    FishKey,
    /// Requests open at once to Fish (the account's plan).
    FishAtOnce,
    /// Kokoro, the voice on this machine: fetched once.
    LocalVoice,
    /// Which theme is in use.
    Theme,
    /// Opens the theme editor.
    EditTheme,
    /// The dictionary's source at this place of the order (0 or 1).
    Dictionary(usize),
    /// The offline dictionary: downloaded or deleted.
    Wiktionary,
    /// A plugin's switch, by its place in `plugins::ALL`.
    Plugin(usize),
    /// An entity kind the reader added, by its place in the stored list.
    Kind(usize),
    /// Writes a new kind.
    AddKind,
    /// A rule the exercises follow, by its place in the list.
    Rule(usize),
}

pub struct SettingsView {
    focus: FocusHandle,
    store: Rc<RefCell<Store>>,
    selected: usize,
    /// Keeps the chosen row on screen as ↑ ↓ move past the window.
    scroll: ScrollHandle,
    /// The kinds the reader added: (key, name, prompt).
    kinds: Vec<bl_store::entities::CustomLabel>,
    /// The rules the next exercises follow.
    rules: Vec<bl_store::study::RuleShown>,
    /// A box being written in: a new kind, or the Fish key.
    adding: Option<(Row, Entity<AnswerBox>)>,
    /// Where the Fish key is kept: the Keychain (a fake in tests).
    keys: KeyStore,
    /// Where the offline dictionary is kept (the data folder) and where its
    /// bytes come from (a fake in tests).
    wiktionary: (PathBuf, wiktionary::Fetch),
}

/// Saves and deletes the Fish key.
#[derive(Clone, Copy)]
pub struct KeyStore {
    pub save: fn(&str) -> bool,
    pub delete: fn(),
}

impl KeyStore {
    pub const KEYCHAIN: KeyStore =
        KeyStore { save: bl_voice::keychain::set_fish_key, delete: bl_voice::keychain::delete_fish_key };
}

/// Where a Fish key is made.
const FISH_KEYS_URL: &str = "https://fish.audio/app/api-keys/";

impl EventEmitter<SettingsClosed> for SettingsView {}
impl EventEmitter<OpenThemeEditor> for SettingsView {}

impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Haiku => "Haiku",
        Source::Wiktionary => "Wikcionario",
        Source::System => "Diccionario del sistema",
    }
}

impl SettingsView {
    pub fn new(store: Rc<RefCell<Store>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let kinds = store.borrow().entity_labels().unwrap_or_default();
        // A download started at launch keeps its row up to date.
        if matches!(bl_voice::kokoro::download_status(), bl_voice::kokoro::engine::Download::Running(..))
            || wiktionary::busy()
        {
            Self::watch_download(cx);
        }
        let rules = store.borrow().rules_in_force().unwrap_or_default();
        // The library's folder; an in-memory store (tests) has none.
        let data = store.borrow().path().and_then(|p| p.parent().map(PathBuf::from)).unwrap_or_default();
        SettingsView {
            wiktionary: (data, wiktionary::kaikki),
            focus,
            store,
            selected: 0,
            scroll: ScrollHandle::new(),
            kinds,
            rules,
            adding: None,
            keys: KeyStore::KEYCHAIN,
        }
    }

    fn rows(&self) -> Vec<Row> {
        let mut r = vec![Row::Goal, Row::NewIdeas, Row::Rate, Row::Volume, Row::FishKey, Row::FishAtOnce, Row::LocalVoice, Row::Theme, Row::EditTheme, Row::Dictionary(0), Row::Dictionary(1), Row::Wiktionary];
        r.extend((0..crate::plugins::ALL.len()).map(Row::Plugin));
        r.extend((0..self.kinds.len()).map(Row::Kind));
        r.push(Row::AddKind);
        r.extend((0..self.rules.len()).map(Row::Rule));
        r
    }

    /// Enter: the theme editor, or the box for a new kind.
    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.rows()[self.selected] {
            Row::EditTheme => cx.emit(OpenThemeEditor),
            Row::LocalVoice => {
                bl_voice::kokoro::start_download();
                Self::watch_download(cx);
            }
            Row::Wiktionary if !wiktionary::busy() => {
                let (dir, fetch) = &self.wiktionary;
                if wiktionary::index_path(dir, DICTIONARY_LANGUAGE).is_file() {
                    wiktionary::delete(dir, DICTIONARY_LANGUAGE);
                    cx.notify();
                } else if !dir.as_os_str().is_empty() {
                    wiktionary::start(dir, DICTIONARY_LANGUAGE, *fetch);
                    Self::watch_download(cx);
                }
            }
            row @ (Row::AddKind | Row::FishKey) => {
                let b = if row == Row::FishKey {
                    cx.new(|cx| AnswerBox::new(if cfg!(target_os = "macos") { "Pega la clave con ⌘V" } else { "Pega la clave con Ctrl+V" }, cx).secret())
                } else {
                    cx.new(|cx| AnswerBox::new("Emoción  ·  o  Emoción = emotion", cx))
                };
                let focus = b.read(cx).focus_handle(cx);
                self.adding = Some((row, b));
                window.focus(&focus, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    /// Redraws while the local voice or the dictionary downloads, so their
    /// rows count up.
    fn watch_download(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                let running = matches!(bl_voice::kokoro::download_status(), bl_voice::kokoro::engine::Download::Running(..));
                if this.update(cx, |_, cx| cx.notify()).is_err() || !(running || wiktionary::busy()) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Enter in the box: the Fish key, or a kind as «Nombre» or «Nombre =
    /// lo que se le pide al modelo».
    fn save_kind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, b)) = self.adding.take() else { return };
        let text = b.read(cx).content.trim().to_string();
        if row == Row::FishKey {
            if !text.is_empty() && (self.keys.save)(&text) {
                bl_voice::fish::set_key(Some(text));
            }
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        let (name, prompt) = match text.split_once('=') {
            Some((n, p)) => (n.trim().to_string(), p.trim().to_string()),
            None => (text.clone(), text.clone()),
        };
        if !name.is_empty() && !prompt.is_empty() {
            let _ = self.store.borrow().add_entity_label(&name, &prompt, crate::measure::now_ms());
            self.kinds_changed(cx);
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cancel_kind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// ⌫ on a kind the reader added, or on the Fish key: taken away.
    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.rows()[self.selected] == Row::FishKey {
            (self.keys.delete)();
            bl_voice::fish::set_key(None);
            cx.notify();
            return;
        }
        if let Row::Rule(i) = self.rows()[self.selected]
            && let Some(r) = self.rules.get(i)
        {
            let _ = self.store.borrow().retire_rule(&r.id, crate::measure::now_ms());
            self.rules = self.store.borrow().rules_in_force().unwrap_or_default();
            self.selected = self.selected.min(self.rows().len() - 1);
            cx.notify();
            return;
        }
        if let Row::Kind(i) = self.rows()[self.selected]
            && let Some(k) = self.kinds.get(i)
        {
            let _ = self.store.borrow().delete_entity_label(&k.key);
            self.kinds_changed(cx);
            self.selected = self.selected.min(self.rows().len() - 1);
            cx.notify();
        }
    }

    /// The list read again, and the worker woken to process the books with
    /// the new kinds.
    fn kinds_changed(&mut self, cx: &mut Context<Self>) {
        self.kinds = self.store.borrow().entity_labels().unwrap_or_default();
        if let Some(jobs) = cx.try_global::<crate::entity_jobs::EntityJobs>() {
            jobs.wake();
        }
    }

    /// The row's value as shown.
    fn value(&self, row: Row) -> String {
        let st = self.store.borrow();
        match row {
            Row::Goal => format!("{} min", prefs::daily_goal_ms(&st) / 60_000),
            Row::NewIdeas => prefs::new_per_day(&st).to_string(),
            Row::Rate => format!("{:.1}×", prefs::tts_rate(&st)),
            Row::Volume => format!("{:.0}%", prefs::tts_volume(&st) * 100.0),
            Row::FishKey => if bl_voice::fish::has_key() { "Guardada".into() } else { "Falta".into() },
            Row::FishAtOnce => prefs::fish_concurrency(&st).to_string(),
            Row::LocalVoice => match bl_voice::kokoro::download_status() {
                bl_voice::kokoro::engine::Download::Running(done, total) if total > 0 => {
                    format!("{}%", done * 100 / total)
                }
                bl_voice::kokoro::engine::Download::Running(..) => "Bajando…".into(),
                _ if bl_voice::kokoro::ready() => "Lista".into(),
                bl_voice::kokoro::engine::Download::Failed(_) => "Reintentar".into(),
                bl_voice::kokoro::engine::Download::Idle => "Bajar".into(),
            },
            Row::Theme => theme::current().name,
            Row::EditTheme => "Abrir".into(),
            Row::Dictionary(place) => source_name(prefs::dictionary_order(&st)[place]).into(),
            Row::Wiktionary => match wiktionary::phase() {
                wiktionary::Phase::Downloading { done, total } if total > 0 => {
                    format!("Descargando {} %", done * 100 / total)
                }
                wiktionary::Phase::Downloading { .. } => "Descargando…".into(),
                wiktionary::Phase::Indexing => "Preparando…".into(),
                phase => match std::fs::metadata(wiktionary::index_path(&self.wiktionary.0, DICTIONARY_LANGUAGE)) {
                    Ok(file) => format!("Descargado · {} MB", file.len().div_ceil(1_000_000)),
                    Err(_) => match phase {
                        wiktionary::Phase::Failed(e) => format!("Error: {e}"),
                        _ => "Sin descargar".into(),
                    },
                },
            },
            Row::Plugin(i) => {
                if crate::plugins::on(&st, crate::plugins::ALL[i].id) { "Sí".into() } else { "No".into() }
            }
            Row::Kind(_) | Row::Rule(_) => "⌫ quitar".into(),
            Row::AddKind => "Enter".into(),
        }
    }

    /// One step of a row: 5 minutes, 5 ideas, a tenth of speed.
    fn change(&mut self, row: Row, dir: i64, cx: &mut Context<Self>) {
        let st = self.store.borrow();
        match row {
            Row::Goal => prefs::set_daily_goal_minutes(&st, prefs::daily_goal_ms(&st) / 60_000 + 5 * dir),
            Row::NewIdeas => prefs::set_new_per_day(&st, prefs::new_per_day(&st) as i64 + 5 * dir),
            Row::Rate => prefs::set_tts_rate(&st, prefs::tts_rate(&st) + 0.1 * dir as f32),
            Row::Volume => {
                prefs::set_tts_volume(&st, prefs::tts_volume(&st) + 0.1 * dir as f32);
            }
            Row::FishAtOnce => prefs::set_fish_concurrency(&st, prefs::fish_concurrency(&st) as i64 + dir),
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
            Row::Dictionary(place) => prefs::step_dictionary(&st, place, dir),
            // Either arrow flips a switch.
            Row::Plugin(i) => {
                let id = crate::plugins::ALL[i].id;
                crate::plugins::set(&st, id, !crate::plugins::on(&st, id));
            }
            Row::Kind(_) | Row::AddKind | Row::FishKey | Row::LocalVoice | Row::Wiktionary | Row::Rule(_) => return,
        }
        cx.notify();
    }

    fn step(&mut self, d: isize, cx: &mut Context<Self>) {
        self.selected = (self.selected as isize + d).clamp(0, self.rows().len() as isize - 1) as usize;
        // The scrolled children are the title, then one per row.
        self.scroll.scroll_to_item(self.selected + 1);
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.rows();
        let first_plugin = all.iter().position(|r| matches!(r, Row::Plugin(_)));
        let first_kind = all.iter().position(|r| matches!(r, Row::Kind(_) | Row::AddKind));
        let first_rule = all.iter().position(|r| matches!(r, Row::Rule(_)));
        let built_in: Vec<&str> = bl_entities::KINDS.iter().map(|k| k.name.as_ref()).collect();
        let add_help = format!(
            "Ya están {}. Escribe el nombre («Emoción») o el nombre y lo que se le pide al modelo («Emoción = emotion»: en inglés y concreto suele salir mejor). Los libros se procesan de nuevo en segundo plano{}.",
            built_in.join(", "),
            crate::tray_note("; el avance", "")
        );
        let problem = theme::current().problems.first().cloned();
        let cards = all.iter().enumerate().map(|(i, &row)| {
            let (label, help): (String, String) = match row {
                Row::Goal => ("Meta diaria de lectura".into(), "Los minutos con la voz sonando que cuentan para la racha.".into()),
                Row::NewIdeas => ("Ideas nuevas al día".into(), "Cuántas ideas sin responder nunca empiezan cada día; los repasos no tienen tope.".into()),
                Row::Rate => ("Velocidad de la voz".into(), "También se cambia leyendo, con < y >.".into()),
                Row::Volume => ("Volumen de la voz".into(), "También se cambia leyendo, con - y =, o en la barra de la voz.".into()),
                Row::FishKey => (
                    "Clave de Fish Audio".into(),
                    fish_key_help("Para las voces naturales de Fish; sin clave se usa la voz local. Cómo conseguirla: 1) crea una cuenta en fish.audio y verifica tu correo (verificar el teléfono da crédito gratis); 2) en API Keys (o abre la página) crea una clave y cópiala: solo se muestra una vez; 3) si tu crédito es 0, añade saldo en API Billing; 4) aquí, Enter, ⌘V y Enter. Se guarda en el Llavero de macOS; ⌫ la borra."),
                ),
                Row::LocalVoice => (
                    "Voz local (Kokoro)".into(),
                    match bl_voice::kokoro::download_status() {
                        bl_voice::kokoro::engine::Download::Failed(e) => format!("No se pudo bajar: {e}. Enter lo intenta de nuevo."),
                        _ => "Una voz natural que lee sin internet ni clave, en español e inglés: se usa cuando no hay clave de Fish o Fish falla. Se baja una vez (unos 170 MB) con Enter; sin clave de Fish, se baja sola.".into(),
                    },
                ),
                Row::FishAtOnce => (
                    "Peticiones a Fish a la vez".into(),
                    "Las que permite tu plan de Fish Audio: 5 pagando por uso, 10 Starter, 15 Growth, 50 Scale. Preparar audio deja una libre para la voz que suena.".into(),
                ),
                Row::Theme => ("Tema".into(), "Colores, letra y tamaños de toda la app. Los temas instalados viven en la carpeta themes/ (f la abre).".into()),
                Row::EditTheme => ("Editar tema".into(), "Cambia cada valor viendo el resultado. Un tema integrado se copia antes de cambiarlo.".into()),
                Row::Dictionary(0) => (
                    "Primera fuente".into(),
                    "A quién se pregunta al hacer clic derecho en una palabra. Haiku la explica en su frase; los demás dan la definición general.".into(),
                ),
                Row::Dictionary(_) => {
                    let last = source_name(prefs::dictionary_order(&self.store.borrow())[2]);
                    ("Segunda fuente".into(), format!("Si la primera no tiene la palabra. La última: {last}."))
                }
                Row::Wiktionary => (
                    "Wikcionario (español)".into(),
                    "Definiciones sin internet, de Wikcionario (CC BY-SA). Enter lo descarga (unos 100 MB, de kaikki.org); si ya está, Enter lo borra.".into(),
                ),
                Row::Plugin(k) => (crate::plugins::ALL[k].name.into(), crate::plugins::ALL[k].about.into()),
                Row::Kind(k) => (self.kinds[k].name.clone(), format!("Se le pide al modelo: «{}»", self.kinds[k].prompt)),
                Row::AddKind => ("Añadir un tipo".into(), add_help.clone()),
                Row::Rule(k) => {
                    let r = &self.rules[k];
                    let whom = r.book.as_ref().map_or("todos los libros".to_string(), |b| format!("«{b}»"));
                    let times = if r.hits > 1 { format!(", dicha {} veces", r.hits) } else { String::new() };
                    (r.text.clone(), format!("La siguen los ejercicios nuevos de {whom}{times}. Viene de tus notas (n) o descartes (x) al estudiar."))
                }
            };
            let title = if Some(i) == first_plugin {
                Some("Plugins")
            } else if Some(i) == first_kind {
                Some("Tipos de entidad")
            } else if Some(i) == first_rule {
                Some("Reglas de los ejercicios")
            } else if row == Row::Theme {
                Some("Tema")
            } else if row == Row::Dictionary(0) {
                Some("Diccionario")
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
            let has_buttons = !matches!(row, Row::Kind(_) | Row::AddKind | Row::FishKey | Row::Wiktionary | Row::Rule(_));
            let progress = match wiktionary::phase() {
                wiktionary::Phase::Downloading { done, total } if row == Row::Wiktionary && total > 0 => {
                    let fraction = (done as f32 / total as f32).min(1.0);
                    Some(
                        div()
                            .mt(look().sp(4.0))
                            .h(px(4.0))
                            .rounded(px(4.0))
                            .bg(look().tint.alpha(0.14))
                            .child(div().h_full().w(gpui::relative(fraction)).rounded(px(4.0)).bg(look().accent)),
                    )
                }
                _ => None,
            };
            let adding = self.adding.clone().filter(|(r, _)| *r == row).map(|(_, b)| {
                div()
                    .key_context("NewKind")
                    .on_action(cx.listener(|v, _: &SaveKind, window, cx| v.save_kind(window, cx)))
                    .on_action(cx.listener(|v, _: &CancelKind, window, cx| v.cancel_kind(window, cx)))
                    .flex()
                    .flex_col()
                    .gap(look().sp(4.0))
                    .child(b)
                    .child(div().text_size(look().fs(12.0)).text_color(look().muted).child("Enter guarda · Esc cancela"))
            });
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
                        .children(warning)
                        .children(progress),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(look().sp(12.0))
                        .when(has_buttons, |d| {
                            d.child(button(("less", i), "−").on_click(cx.listener(move |v, _, _, cx| v.change(row, -1, cx))))
                        })
                        .child(div().min_w(px(72.0)).max_w(px(240.0)).text_center().text_size(look().fs(18.0)).text_color(look().text).child(self.value(row)))
                        .when(has_buttons, |d| {
                            d.child(button(("more", i), "+").on_click(cx.listener(move |v, _, _, cx| v.change(row, 1, cx))))
                        }),
                ))
                .children(adding)
        })
        .collect::<Vec<_>>();
        div()
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_action(cx.listener(|v, _: &SettingUp, _, cx| v.step(-1, cx)))
            .on_action(cx.listener(|v, _: &SettingDown, _, cx| v.step(1, cx)))
            .on_action(cx.listener(|v, _: &SettingLess, _, cx| v.change(v.rows()[v.selected], -1, cx)))
            .on_action(cx.listener(|v, _: &SettingMore, _, cx| v.change(v.rows()[v.selected], 1, cx)))
            .on_action(cx.listener(|v, _: &SettingOpen, window, cx| v.open(window, cx)))
            .on_action(cx.listener(|v, _: &SettingDelete, _, cx| v.delete(cx)))
            .on_action(cx.listener(|v, _: &SettingGuide, _, _| {
                if v.rows()[v.selected] == Row::FishKey {
                    let _ = std::process::Command::new(opener(std::env::consts::OS)).arg(FISH_KEYS_URL).spawn();
                }
            }))
            .on_action(cx.listener(|_, _: &OpenThemesFolder, _, _| {
                if let Some(dir) = theme::themes_dir() {
                    let _ = std::process::Command::new(opener(std::env::consts::OS)).arg(dir).spawn();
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
                    .child("↑ ↓ elegir · ← → cambiar (se guarda al momento) · Enter abrir · ⌫ quitar · o página de Fish · f carpeta de temas · Esc volver"),
            )
    }
}

/// The program that opens a link or a folder on `os` (`std::env::consts::OS`).
fn opener(os: &str) -> &'static str {
    match os {
        "macos" => "open",
        // Takes a URL or a folder, with no shell to quote for.
        "windows" => "explorer",
        _ => "xdg-open",
    }
}

/// The Fish key's help, written for macOS, with this system's names.
fn fish_key_help(mac: &str) -> String {
    if cfg!(target_os = "macos") {
        mac.into()
    } else {
        mac.replace("⌘V", "Ctrl+V").replace("el Llavero de macOS", "el almacén de claves del sistema")
    }
}

#[cfg(test)]
impl SettingsView {
    pub fn shown(&self, i: usize) -> String {
        self.value(self.rows()[i])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_system_opens_with_its_own_program() {
        assert_eq!(super::opener("macos"), "open");
        assert_eq!(super::opener("linux"), "xdg-open");
        assert_eq!(super::opener("windows"), "explorer");
    }

    use super::*;
    use gpui::TestAppContext;

    #[gpui::test]
    fn a_kind_is_added_with_its_prompt_and_taken_away(cx: &mut TestAppContext) {
        cx.update(|cx| cx.bind_keys(crate::key_bindings()));
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        let (view, cx) = cx.add_window_view(|window, cx| SettingsView::new(store.clone(), window, cx));
        let last = view.read_with(cx, |v, _| v.rows().len() - 1);
        view.update(cx, |v, _| v.selected = last);
        cx.simulate_keystrokes("enter");
        let input = view.read_with(cx, |v, _| v.adding.clone()).expect("Enter opens the box").1;
        input.update_in(cx, |b, window, cx| {
            use gpui::EntityInputHandler;
            b.replace_text_in_range(None, "Emoción = emotion", window, cx);
        });
        cx.simulate_keystrokes("enter");
        let kinds = store.borrow().entity_labels().unwrap();
        assert_eq!(kinds.len(), 1);
        assert_eq!((kinds[0].name.as_str(), kinds[0].prompt.as_str()), ("Emoción", "emotion"));
        assert!(view.read_with(cx, |v, _| v.adding.is_none()), "the box closes");
        // The new kind is the row before «Añadir un tipo».
        let rows = view.read_with(cx, |v, _| v.rows());
        assert_eq!(rows[rows.len() - 2], Row::Kind(0));
        view.update(cx, |v, _| v.selected = rows.len() - 2);
        cx.simulate_keystrokes("backspace");
        assert!(store.borrow().entity_labels().unwrap().is_empty(), "⌫ takes it away");
    }

    #[gpui::test]
    fn the_dictionary_order_is_changed_and_kept(cx: &mut TestAppContext) {
        use Source::{Haiku, System, Wiktionary};
        cx.update(|cx| cx.bind_keys(crate::key_bindings()));
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        let (view, cx) = cx.add_window_view(|window, cx| SettingsView::new(store.clone(), window, cx));
        let row = view.read_with(cx, |v, _| v.rows().iter().position(|r| *r == Row::Dictionary(0)).unwrap());
        assert_eq!(prefs::dictionary_order(&store.borrow()), [Haiku, Wiktionary, System]);
        view.update(cx, |v, _| v.selected = row);
        cx.simulate_keystrokes("right");
        assert_eq!(prefs::dictionary_order(&store.borrow()), [Wiktionary, Haiku, System]);
        cx.simulate_keystrokes("down right");
        assert_eq!(prefs::dictionary_order(&store.borrow()), [Wiktionary, System, Haiku], "never the first's");
        let (view, cx) = cx.add_window_view(|window, cx| SettingsView::new(store.clone(), window, cx));
        assert_eq!(view.read_with(cx, |v, _| (v.shown(row), v.shown(row + 1))), ("Wikcionario".into(), "Diccionario del sistema".into()));
    }

    #[gpui::test]
    fn the_dictionary_row_follows_the_download(cx: &mut TestAppContext) {
        use std::{io::Read, sync::Mutex, sync::mpsc};
        /// Gives the first 43 % of the bytes, then waits to be told to go on.
        struct Held(Vec<u8>, usize, Option<mpsc::Receiver<()>>);
        impl Read for Held {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                let mut end = (self.0.len() * 43).div_ceil(100);
                if self.1 >= end {
                    if let Some(go) = self.2.take() {
                        let _ = go.recv();
                    }
                    self.2 = None;
                    end = self.0.len();
                } else if self.2.is_none() {
                    end = self.0.len();
                }
                let n = (end - self.1).min(buf.len());
                buf[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
                self.1 += n;
                Ok(n)
            }
        }
        static GO: Mutex<Option<mpsc::Receiver<()>>> = Mutex::new(None);
        fn settled() {
            for _ in 0..500 {
                if !wiktionary::busy() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("still busy");
        }

        let dir = std::env::temp_dir().join(format!("bl-app-settings-wiktionary-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        cx.update(|cx| cx.bind_keys(crate::key_bindings()));
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        let (view, cx) = cx.add_window_view(|window, cx| SettingsView::new(store.clone(), window, cx));
        let row = view.read_with(cx, |v, _| v.rows().iter().position(|r| *r == Row::Wiktionary).unwrap());
        let shown = |cx: &mut gpui::VisualTestContext| view.read_with(cx, |v, _| v.shown(row));
        view.update(cx, |v, _| {
            v.selected = row;
            v.wiktionary = (dir.clone(), |_| Err("sin red".into()));
        });
        assert_eq!(shown(cx), "Sin descargar");
        cx.simulate_keystrokes("enter");
        settled();
        assert_eq!(shown(cx), "Error: sin red");

        let (go, wait) = mpsc::channel();
        *GO.lock().unwrap() = Some(wait);
        view.update(cx, |v, _| {
            v.wiktionary.1 = |_| {
                let bytes = crate::wiktionary::tests::fixture();
                let total = bytes.len() as u64;
                Ok((Box::new(Held(bytes, 0, GO.lock().unwrap().take())), total))
            };
        });
        cx.simulate_keystrokes("enter");
        // The bytes held back are at 43 %, rounded down from a whole byte.
        let total = crate::wiktionary::tests::fixture().len();
        let want = format!("Descargando {} %", (total * 43).div_ceil(100) * 100 / total);
        for _ in 0..500 {
            if shown(cx) == want {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(shown(cx), want);
        go.send(()).unwrap();
        settled();
        assert_eq!(shown(cx), "Descargado · 1 MB");
        cx.simulate_keystrokes("enter");
        assert_eq!(shown(cx), "Sin descargar", "Enter deletes it");
        assert!(!wiktionary::index_path(&dir, DICTIONARY_LANGUAGE).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[gpui::test]
    fn the_fish_key_is_pasted_kept_and_taken_away(cx: &mut TestAppContext) {
        use std::sync::Mutex;
        static SAVED: Mutex<Option<String>> = Mutex::new(None);
        cx.update(|cx| cx.bind_keys(crate::key_bindings()));
        let store = Rc::new(RefCell::new(Store::open_in_memory().unwrap()));
        let (view, cx) = cx.add_window_view(|window, cx| SettingsView::new(store.clone(), window, cx));
        let row = view.read_with(cx, |v, _| v.rows().iter().position(|r| *r == Row::FishKey).unwrap());
        view.update(cx, |v, _| {
            v.selected = row;
            v.keys = KeyStore {
                save: |k| {
                    *SAVED.lock().unwrap() = Some(k.to_string());
                    true
                },
                delete: || *SAVED.lock().unwrap() = None,
            };
        });
        cx.simulate_keystrokes("enter");
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("  abc123\n".into()));
        cx.simulate_keystrokes("secondary-v enter");
        assert_eq!(SAVED.lock().unwrap().as_deref(), Some("abc123"), "pasted, trimmed and kept");
        assert!(bl_voice::fish::has_key(), "in use at once");
        assert_eq!(view.read_with(cx, |v, _| v.shown(row)), "Guardada");
        cx.simulate_keystrokes("backspace");
        assert!(SAVED.lock().unwrap().is_none() && !bl_voice::fish::has_key());
        assert_eq!(view.read_with(cx, |v, _| v.shown(row)), "Falta");
    }
}
