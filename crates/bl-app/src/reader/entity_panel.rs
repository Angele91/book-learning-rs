//! The entities panel (⇧L), docked where the contents go: the book's
//! entities by type, most mentioned first, then the ones not drawn with the
//! rule that left each out, then the ones the reader removed. Enter goes to
//! the next mention, `t` changes the type, ⌫ removes or restores, `d` asks
//! Haiku for a description and `e` writes one. `-` `=` lower or raise the
//! selected entity's kind's threshold, `[` `]` its minimum of mentions, for
//! every book.

use bl_entities::{Label, group::Hidden};
use bl_store::entities::EntityOverride;
use gpui::{Context, Focusable, Window, div, prelude::*, px};

use super::{Reader, TOC_W};
use crate::measure::now_ms;
use crate::theme::look;

gpui::actions!(
    entities,
    [
        EntitiesUp,
        EntitiesDown,
        EntitiesNext,
        EntitiesRetype,
        EntitiesRemove,
        EntitiesDescribe,
        EntitiesEdit,
        SaveDescription,
        CancelDescription,
        EntitiesLooser,
        EntitiesStricter,
        EntitiesFewerMentions,
        EntitiesMoreMentions,
        EntitiesClose,
        ToggleEntityPanel
    ]
);

/// One step of the threshold.
const THRESHOLD_STEP: f32 = 0.05;

/// Where the panel is: the selected entity (by key, so a correction that
/// moves it keeps it selected) and the last mention it went to.
pub(super) struct EntityPanel {
    selected: Option<String>,
    jumped: Option<(String, usize)>,
    /// `d`: the entity Haiku is describing now, or what went wrong.
    describing: Option<(String, Option<String>)>,
    /// `e`: the entity whose description is being written.
    editing: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Section {
    Kind(usize),
    Below,
    Removed,
}

impl Reader {
    /// Every kind, in colour order.
    fn kinds(&self) -> &[Label] {
        self.entities.as_ref().map_or(&[], |(s, _)| &s.kinds)
    }

    /// The entities in the panel's order, with their section.
    fn panel_rows(&self) -> Vec<(usize, Section)> {
        let Some((shown, _)) = &self.entities else { return Vec::new() };
        let section = |i: usize| {
            let e = &shown.entities[i];
            match (&e.hidden, shown.kinds.iter().position(|l| l.key == e.label)) {
                (Some(Hidden::Removed), _) => Section::Removed,
                (None, Some(k)) => Section::Kind(k),
                _ => Section::Below,
            }
        };
        let order = |s: Section| match s {
            Section::Kind(k) => k,
            Section::Below => shown.kinds.len(),
            Section::Removed => shown.kinds.len() + 1,
        };
        let mut rows: Vec<(usize, Section)> = (0..shown.entities.len()).map(|i| (i, section(i))).collect();
        // Stable: within a section, most mentioned first, as grouped.
        rows.sort_by_key(|&(_, s)| order(s));
        rows
    }

    fn selected_row(&self, rows: &[(usize, Section)]) -> usize {
        let (Some(p), Some((shown, _))) = (&self.entity_panel, &self.entities) else { return 0 };
        p.selected
            .as_ref()
            .and_then(|key| rows.iter().position(|&(i, _)| shown.entities[i].key == *key))
            .unwrap_or(0)
    }

    /// ⇧L: the panel, opened (drawing the entities if they were not) or
    /// closed (they stay drawn; ⇧E puts them away).
    pub(super) fn toggle_entity_panel(&mut self, _: &ToggleEntityPanel, window: &mut Window, cx: &mut Context<Self>) {
        let top = self.top_anchor(window);
        if self.entity_panel.take().is_some() {
            self.keep_place(top);
            window.focus(&self.focus, cx);
            cx.notify();
            return;
        }
        self.toc = None;
        self.marks = None;
        if self.entities.is_none() {
            self.reload_entities();
        }
        self.entity_panel = Some(EntityPanel { selected: None, jumped: None, describing: None, editing: None });
        let rows = self.panel_rows();
        if let (Some(p), Some((shown, _))) = (&mut self.entity_panel, &self.entities) {
            p.selected = rows.first().map(|&(i, _)| shown.entities[i].key.clone());
        }
        self.keep_place(top);
        window.focus(&self.entity_focus, cx);
        cx.notify();
    }

    fn entities_move(&mut self, d: isize, cx: &mut Context<Self>) {
        let rows = self.panel_rows();
        if rows.is_empty() {
            return;
        }
        let at = (self.selected_row(&rows) as isize + d).clamp(0, rows.len() as isize - 1) as usize;
        if let (Some(p), Some((shown, _))) = (&mut self.entity_panel, &self.entities) {
            p.selected = Some(shown.entities[rows[at].0].key.clone());
        }
        self.entity_scroll.scroll_to_item(at);
        cx.notify();
    }

    /// Enter: the selected entity's next mention after the last one it went
    /// to, or the first at or after the page on show; round to the first.
    fn entities_next(&mut self, _: &EntitiesNext, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.panel_rows();
        let Some(&(i, _)) = rows.get(self.selected_row(&rows)) else { return };
        let top = self.top_anchor(window).unwrap_or_default();
        let (chapter, here) = (self.chapter as i64, top);
        let Some((shown, _)) = &self.entities else { return };
        let e = &shown.entities[i];
        let places: Vec<(i64, String)> =
            e.mentions.iter().map(|&m| (shown.mentions[m].chapter_index, shown.mentions[m].block_id.clone())).collect();
        if places.is_empty() {
            return;
        }
        let last = self.entity_panel.as_ref().and_then(|p| p.jumped.clone()).filter(|(k, _)| *k == e.key).map(|(_, n)| n);
        let nth = match last {
            // The next mention in another paragraph: one paragraph may name it twice.
            Some(n) => (n + 1..places.len()).find(|&k| places[k] != places[n]).unwrap_or(0),
            None => places.iter().position(|(c, b)| (*c, b.as_str()) >= (chapter, here.as_str())).unwrap_or(0),
        };
        let key = e.key.clone();
        let (c, block) = places[nth].clone();
        if let Some(p) = &mut self.entity_panel {
            p.jumped = Some((key, nth));
        }
        self.chapter = (c.max(0) as usize).min(self.book.chapters().saturating_sub(1));
        self.page = 0;
        self.pending_anchor = Some(block);
        cx.notify();
    }

    /// `t`: the next type; back to the one the model gave, the correction
    /// goes.
    fn entities_retype(&mut self, _: &EntitiesRetype, _: &mut Window, cx: &mut Context<Self>) {
        let rows = self.panel_rows();
        let Some(&(i, _)) = rows.get(self.selected_row(&rows)) else { return };
        let Some((shown, _)) = &self.entities else { return };
        let e = &shown.entities[i];
        let kinds = &shown.kinds;
        let now = kinds.iter().position(|l| l.key == e.label).unwrap_or(kinds.len() - 1);
        let next = kinds[(now + 1) % kinds.len()].key.to_string();
        let detected = e.key.split(':').next().unwrap_or_default();
        let o = (next != detected).then_some(EntityOverride::Label(next));
        let key = e.key.clone();
        self.correct(&key, o.as_ref(), cx);
    }

    /// ⌫: removed as a false positive, or restored.
    fn entities_remove(&mut self, _: &EntitiesRemove, _: &mut Window, cx: &mut Context<Self>) {
        let rows = self.panel_rows();
        let Some(&(i, _)) = rows.get(self.selected_row(&rows)) else { return };
        let Some((shown, _)) = &self.entities else { return };
        let key = shown.entities[i].key.clone();
        let removed = shown.overrides.get(&key) == Some(&EntityOverride::Removed);
        self.correct(&key, (!removed).then_some(&EntityOverride::Removed), cx);
    }

    /// `d`: Haiku describes the selected entity now (shown or not), in the
    /// background; the panel says so meanwhile.
    fn entities_describe(&mut self, _: &EntitiesDescribe, _: &mut Window, cx: &mut Context<Self>) {
        let rows = self.panel_rows();
        let Some(&(i, _)) = rows.get(self.selected_row(&rows)) else { return };
        let Some((shown, _)) = &self.entities else { return };
        let key = shown.entities[i].key.clone();
        let Some(store) = &self.store else { return };
        let (db, epub) = {
            let s = store.borrow();
            (s.path(), s.book(&self.book_id).ok().flatten().map(|b| b.file_path))
        };
        let (Some(db), Some(epub)) = (db, epub) else { return };
        if let Some(p) = &mut self.entity_panel {
            p.describing = Some((key.clone(), None));
        }
        let book_id = self.book_id.clone();
        let task = cx.background_executor().spawn({
            let key = key.clone();
            async move {
                let store = bl_store::Store::open(&db).map_err(|e| e.to_string())?;
                let claude = bl_ai::Claude::from_keychain(Some(bl_ai::entities::MODEL.into()));
                bl_entities::writing::describe(&store, &claude, &book_id, &epub, &[key], now_ms).map_err(|e| e.to_string())
            }
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(p) = &mut this.entity_panel {
                    p.describing = match r {
                        Ok(n) if n > 0 => None,
                        Ok(_) => Some((key, Some("no se pudo describir".into()))),
                        Err(e) => Some((key, Some(e))),
                    };
                }
                this.reload_entities();
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// `e`: the selected entity's description, to write or change; Enter
    /// keeps it (Haiku never writes over it), an empty one takes it away.
    fn entities_edit(&mut self, _: &EntitiesEdit, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.panel_rows();
        let Some(&(i, _)) = rows.get(self.selected_row(&rows)) else { return };
        let Some((shown, _)) = &self.entities else { return };
        let key = shown.entities[i].key.clone();
        let text = shown.descriptions.get(&key).cloned().unwrap_or_default();
        self.description_box.update(cx, |b, cx| b.set(&text, cx));
        if let Some(p) = &mut self.entity_panel {
            p.editing = Some(key);
        }
        let focus = self.description_box.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn save_description(&mut self, _: &SaveDescription, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.entity_panel.as_mut().and_then(|p| p.editing.take()) else { return };
        let text = self.description_box.read(cx).content.trim().to_string();
        if let Some(store) = &self.store {
            let s = store.borrow();
            let _ = if text.is_empty() {
                s.delete_entity_description(&self.book_id, &key)
            } else {
                s.set_entity_description(&self.book_id, &key, &text, true, now_ms())
            };
        }
        self.reload_entities();
        window.focus(&self.entity_focus, cx);
        cx.notify();
    }

    fn cancel_description(&mut self, _: &CancelDescription, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.entity_panel {
            p.editing = None;
        }
        window.focus(&self.entity_focus, cx);
        cx.notify();
    }

    /// `-` `=` `[` `]`: the selected entity's kind's threshold or minimum of
    /// mentions, one step, for every book.
    fn change_rule(&mut self, threshold: f32, mentions: isize, cx: &mut Context<Self>) {
        let rows = self.panel_rows();
        let Some(&(i, _)) = rows.get(self.selected_row(&rows)) else { return };
        let Some((shown, _)) = &self.entities else { return };
        let Some(kind) = shown.kinds.iter().find(|l| l.key == shown.entities[i].label).cloned() else { return };
        let Some(store) = &self.store else { return };
        {
            let s = store.borrow();
            let mut set = s.entity_kind_settings().ok().and_then(|m| m.get(kind.key.as_ref()).copied()).unwrap_or_default();
            if threshold != 0.0 {
                set.threshold = Some(((kind.threshold + threshold) * 100.0).round() / 100.0);
            }
            if mentions != 0 {
                let now = kind.min_mentions.unwrap_or(bl_entities::MIN_MENTIONS) as isize;
                set.min_mentions = Some((now + mentions).max(1) as usize);
            }
            let _ = s.set_entity_kind_settings(&kind.key, &set);
        }
        self.reload_entities();
        let rows = self.panel_rows();
        let at = self.selected_row(&rows);
        self.entity_scroll.scroll_to_item(at);
        cx.notify();
    }

    fn correct(&mut self, key: &str, o: Option<&EntityOverride>, cx: &mut Context<Self>) {
        if let Some(store) = &self.store {
            let _ = store.borrow().set_entity_override(&self.book_id, key, o, now_ms());
        }
        self.reload_entities();
        let rows = self.panel_rows();
        let at = self.selected_row(&rows);
        self.entity_scroll.scroll_to_item(at);
        cx.notify();
    }

    /// The panel, beside the page.
    pub(super) fn entity_panel_view(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        self.entity_panel.as_ref()?;
        let (shown, done) = self.entities.as_ref()?;
        let rows = self.panel_rows();
        let selected = self.selected_row(&rows);
        let total = self.book.chapters();
        let jumped = self.entity_panel.as_ref().and_then(|p| p.jumped.clone());
        let mut previous: Option<Section> = None;
        let items = rows.iter().enumerate().map(|(row, &(i, section))| {
            let e = &shown.entities[i];
            let header = (previous != Some(section)).then(|| {
                let count = rows.iter().filter(|r| r.1 == section).count();
                match section {
                    Section::Kind(k) => {
                        let l = &self.kinds()[k];
                        let min = l.min_mentions.unwrap_or(bl_entities::MIN_MENTIONS);
                        // Techniques come from Haiku, with no confidence.
                        if l.prompt.is_empty() {
                            format!("{} · {count} · mín. {min} menciones", l.name)
                        } else {
                            format!("{} · {count} · umbral {:.2} · mín. {min} menciones", l.name, l.threshold)
                        }
                    }
                    Section::Below => format!("Bajo el umbral · {count}"),
                    Section::Removed => format!("Borradas · {count}"),
                }
            });
            previous = Some(section);
            let kind = shown.kinds.iter().position(|l| l.key == e.label);
            let colour = match (section, kind) {
                (Section::Kind(_), Some(k)) => look().entity(k as u8),
                _ => look().muted,
            };
            let mut detail: Vec<String> = Vec::new();
            if section != Section::Kind(kind.unwrap_or(usize::MAX)) {
                detail.push(kind.map_or_else(|| e.label.clone(), |k| shown.kinds[k].name.to_string()));
            }
            match &e.hidden {
                Some(Hidden::NotAName) => detail.push("no parece un nombre".into()),
                Some(Hidden::LowConfidence { mean, threshold }) => {
                    detail.push(format!("confianza {mean:.2}, umbral {threshold:.2}"))
                }
                Some(Hidden::FewMentions { count, min }) => detail.push(format!("{count} menciones, mínimo {min}")),
                Some(Hidden::Removed) => detail.push("la borraste tú".into()),
                None => {}
            }
            if matches!(shown.overrides.get(&e.key), Some(EntityOverride::Label(_))) {
                detail.push("tipo corregido".into());
            }
            if let Some((k, n)) = &jumped
                && *k == e.key
            {
                detail.push(format!("mención {} de {}", n + 1, e.mentions.len()));
            }
            let editing = self.entity_panel.as_ref().and_then(|p| p.editing.as_ref()) == Some(&e.key);
            let description = if editing { None } else { shown.descriptions.get(&e.key).cloned() };
            let note = editing.then(|| {
                div()
                    .key_context("EntityNote")
                    .on_action(cx.listener(Self::save_description))
                    .on_action(cx.listener(Self::cancel_description))
                    .flex()
                    .flex_col()
                    .gap(look().sp(2.0))
                    .child(self.description_box.clone())
                    .child(
                        div()
                            .text_size(look().fs(11.0))
                            .text_color(look().muted)
                            .child("Enter guarda · vacía la borra · Esc cancela"),
                    )
            });
            let describing = self.entity_panel.as_ref().and_then(|p| p.describing.clone()).filter(|(k, _)| *k == e.key).map(
                |(_, err)| err.map_or_else(|| "Describiendo…".to_string(), |e| format!("No se pudo describir: {e}")),
            );
            let aliases = (!e.aliases.is_empty()).then(|| {
                let shown_aliases: Vec<&str> = e.aliases.iter().take(3).map(String::as_str).collect();
                let more = e.aliases.len().saturating_sub(3);
                let mut s = shown_aliases.join(", ");
                if more > 0 {
                    s += &format!(" y {more} más");
                }
                s
            });
            div()
                .id(("entity", row))
                .flex_none()
                .flex()
                .flex_col()
                .children(header.map(|h| {
                    div()
                        .pt(px(if row == 0 { 0.0 } else { 10.0 }))
                        .pb(px(4.0))
                        .text_size(look().fs(11.0))
                        .text_color(look().muted)
                        .child(h)
                }))
                .child(
                    div()
                        .id(("entity-card", row))
                        .px(look().sp(10.0))
                        .py(look().sp(6.0))
                        .rounded(look().r(6.0))
                        .bg(if row == selected { look().accent.alpha(0.2) } else { look().tint.alpha(0.03) })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let key = this.entities.as_ref().map(|(s, _)| s.entities[i].key.clone());
                            if let Some(p) = &mut this.entity_panel {
                                p.selected = key;
                            }
                            this.entities_next(&EntitiesNext, window, cx);
                        }))
                        .flex()
                        .flex_col()
                        .gap(look().sp(2.0))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .gap(look().sp(8.0))
                                .child(
                                    div()
                                        .text_size(look().fs(14.0))
                                        .font_weight(gpui::FontWeight::BOLD)
                                        .text_color(colour)
                                        .child(e.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(look().fs(12.0))
                                        .text_color(look().muted)
                                        .child(e.mentions.len().to_string()),
                                ),
                        )
                        .children(aliases.map(|a| {
                            div().text_size(look().fs(12.0)).text_color(look().muted).line_clamp(1).text_ellipsis().child(a)
                        }))
                        .children(description.map(|t| {
                            div().text_size(look().fs(12.0)).line_height(look().fs(17.0)).text_color(look().text).line_clamp(4).child(t)
                        }))
                        .children(note)
                        .children(describing.map(|t| div().text_size(look().fs(12.0)).text_color(look().accent).child(t)))
                        .when(!detail.is_empty(), |d| {
                            d.child(div().text_size(look().fs(12.0)).text_color(look().faint).child(detail.join(" · ")))
                        }),
                )
        });
        let shown_count: usize = shown.counts.iter().sum();
        let mut title = format!("Entidades · {shown_count}");
        if *done < total {
            title += &format!(" · {done} de {total} capítulos");
        }
        Some(
            div()
                .key_context("Entities")
                .track_focus(&self.entity_focus)
                .on_action(cx.listener(|this, _: &EntitiesUp, _, cx| this.entities_move(-1, cx)))
                .on_action(cx.listener(|this, _: &EntitiesDown, _, cx| this.entities_move(1, cx)))
                .on_action(cx.listener(Self::entities_next))
                .on_action(cx.listener(Self::entities_retype))
                .on_action(cx.listener(Self::entities_remove))
                .on_action(cx.listener(Self::entities_describe))
                .on_action(cx.listener(Self::entities_edit))
                .on_action(cx.listener(|this, _: &EntitiesLooser, _, cx| this.change_rule(-THRESHOLD_STEP, 0, cx)))
                .on_action(cx.listener(|this, _: &EntitiesStricter, _, cx| this.change_rule(THRESHOLD_STEP, 0, cx)))
                .on_action(cx.listener(|this, _: &EntitiesFewerMentions, _, cx| this.change_rule(0.0, -1, cx)))
                .on_action(cx.listener(|this, _: &EntitiesMoreMentions, _, cx| this.change_rule(0.0, 1, cx)))
                .on_action(cx.listener(|this, _: &EntitiesClose, window, cx| {
                    this.toggle_entity_panel(&ToggleEntityPanel, window, cx)
                }))
                .on_action(cx.listener(Self::toggle_entity_panel))
                .flex_none()
                .h_full()
                .w(px(TOC_W))
                .bg(look().sunken)
                .border_r_1()
                .border_color(look().rule)
                .p(look().sp(16.0))
                .flex()
                .flex_col()
                .gap(look().sp(10.0))
                .child(div().text_size(look().fs(16.0)).text_color(look().text).child(title))
                .child(
                    div()
                        .id("entities-list")
                        .track_scroll(&self.entity_scroll)
                        .flex_1()
                        .min_h(px(0.0))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(look().sp(4.0))
                        .children(items)
                        .when(rows.is_empty(), |d| {
                            d.child(div().text_size(look().fs(13.0)).text_color(look().muted).child(if *done == 0 {
                                format!("Este libro aún no se ha procesado{}.", crate::tray_note(": el progreso", ""))
                            } else {
                                "No se encontraron entidades.".to_string()
                            }))
                        }),
                )
                .child(
                    div()
                        .text_size(look().fs(12.0))
                        .text_color(look().muted)
                        .child("↑ ↓ elegir · Enter siguiente mención · t tipo · ⌫ borrar o restaurar · d describir · e escribir descripción · - = umbral del tipo · [ ] mínimo de menciones · Esc cerrar"),
                )
                .into_any_element(),
        )
    }

    /// What the description box holds, for tests.
    #[cfg(test)]
    pub fn description_text(&self, cx: &gpui::App) -> String {
        self.description_box.read(cx).content.clone()
    }

    /// The panel's rows as (name, section), for tests.
    #[cfg(test)]
    pub fn entity_rows(&self) -> Vec<(String, String)> {
        let Some((shown, _)) = &self.entities else { return Vec::new() };
        self.panel_rows()
            .into_iter()
            .map(|(i, s)| {
                let section = match s {
                    Section::Kind(k) => shown.kinds[k].key.to_string(),
                    Section::Below => "below".into(),
                    Section::Removed => "removed".into(),
                };
                (shown.entities[i].name.clone(), section)
            })
            .collect()
    }
}
