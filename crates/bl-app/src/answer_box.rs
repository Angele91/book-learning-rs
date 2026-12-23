//! The box a written answer is typed into. Text arrives through the
//! platform's input handler, so accents and dead keys («á», «ñ») compose as
//! they do anywhere on macOS; the caret is always at the end (an answer is
//! written forwards, and Backspace fixes the last word).

use std::ops::Range;

use gpui::{
    App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Focusable, Pixels, UTF16Selection,
    Window, actions, canvas, div, prelude::*, px,
};

use crate::theme::look;

actions!(answer_box, [Backspace, Paste]);

pub struct AnswerBox {
    focus: FocusHandle,
    pub content: String,
    marked: Option<Range<usize>>,
    placeholder: String,
    /// A secret (a key): shown as dots, one line.
    masked: bool,
    /// One line high (the search box).
    single_line: bool,
}

impl AnswerBox {
    pub fn new(placeholder: &str, cx: &mut Context<Self>) -> Self {
        AnswerBox {
            focus: cx.focus_handle(),
            content: String::new(),
            marked: None,
            placeholder: placeholder.into(),
            masked: false,
            single_line: false,
        }
    }

    /// For a key: what is typed or pasted is shown as dots.
    pub fn secret(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn single_line(mut self) -> Self {
        self.single_line = true;
        self
    }

    /// ⌘V: the clipboard's text at the end (one line for a secret).
    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
        let text = if self.masked {
            text.split_whitespace().collect::<String>()
        } else if self.single_line {
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            text
        };
        self.marked = None;
        self.content.push_str(&text);
        cx.notify();
    }

    /// Starts from `text` (an existing note being edited).
    pub fn set(&mut self, text: &str, cx: &mut Context<Self>) {
        self.content = text.to_string();
        self.marked = None;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.content.clear();
        self.marked = None;
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        if self.marked.is_none() {
            self.content.pop();
            cx.notify();
        }
    }

    fn utf8(&self, utf16: usize) -> usize {
        let mut n16 = 0;
        for (i, c) in self.content.char_indices() {
            if n16 >= utf16 {
                return i;
            }
            n16 += c.len_utf16();
        }
        self.content.len()
    }

    fn utf16(&self, utf8: usize) -> usize {
        self.content[..utf8.min(self.content.len())].encode_utf16().count()
    }

    fn end(&self) -> Range<usize> {
        self.content.len()..self.content.len()
    }

    fn replace(&mut self, range: Option<Range<usize>>, text: &str) -> Range<usize> {
        let range = range
            .map(|r| self.utf8(r.start)..self.utf8(r.end))
            .or(self.marked.clone())
            .unwrap_or_else(|| self.end());
        self.content.replace_range(range.clone(), text);
        range.start..range.start + text.len()
    }
}

impl Focusable for AnswerBox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for AnswerBox {
    fn text_for_range(&mut self, r: Range<usize>, actual: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        let range = self.utf8(r.start)..self.utf8(r.end);
        actual.replace(self.utf16(range.start)..self.utf16(range.end));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.utf16(self.content.len());
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn set_selected_text_range(&mut self, _: Range<usize>, _: &mut Window, _: &mut Context<Self>) {}

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.utf16(self.content.len()))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|r| {
            let s = &self.content;
            s[..r.start].encode_utf16().count()..s[..r.end].encode_utf16().count()
        })
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.replace(range, text);
        self.marked = None;
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let inserted = self.replace(range, text);
        self.marked = (!text.is_empty()).then_some(inserted);
        cx.notify();
    }

    fn bounds_for_range(&mut self, _: Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(&mut self, _: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.utf16(self.content.len()))
    }
}

impl Render for AnswerBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let entity = cx.entity();
        let focus = self.focus.clone();
        let empty = self.content.is_empty();
        let shown = if empty {
            self.placeholder.clone()
        } else if self.masked {
            "•".repeat(self.content.chars().count().min(48))
        } else {
            self.content.clone()
        };
        div()
            .key_context("AnswerBox")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::paste))
            .relative()
            .w_full()
            .min_h(px(if self.masked || self.single_line { 44.0 } else { 96.0 }))
            .p(look().sp(12.0))
            .rounded(look().r(6.0))
            .bg(look().sunken)
            .border_1()
            .border_color(if focused { look().accent } else { look().rule })
            .text_size(look().fs(18.0))
            .line_height(look().fs(26.0))
            .text_color(if empty { look().faint } else { look().text })
            .child(
                // Where the platform sends typed text while this box has focus.
                canvas(|_, _, _| {}, move |bounds, _, window, cx| {
                    window.handle_input(&focus, ElementInputHandler::new(bounds, entity.clone()), cx);
                })
                .absolute()
                .size_full(),
            )
            .child(format!("{shown}{}", if focused && !empty { "▏" } else { "" }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn typing_composes_and_backspace_removes(cx: &mut gpui::TestAppContext) {
        let (view, cx) = cx.add_window_view(|_, cx| AnswerBox::new("…", cx));
        view.update_in(cx, |b, window, cx| {
            b.replace_text_in_range(None, "cora", window, cx);
            // A dead key: «´» marked, then replaced by «z» composed… as «ó».
            b.replace_and_mark_text_in_range(None, "´", None, window, cx);
            b.replace_text_in_range(None, "ó", window, cx);
            b.replace_text_in_range(None, "n", window, cx);
        });
        assert_eq!(view.read_with(cx, |b, _| b.content.clone()), "coraón");
        view.update_in(cx, |b, window, cx| b.backspace(&Backspace, window, cx));
        assert_eq!(view.read_with(cx, |b, _| b.content.clone()), "coraó");
        view.update_in(cx, |b, window, cx| {
            assert_eq!(b.text_length_utf16(window, cx), Some(5));
        });
    }
}
