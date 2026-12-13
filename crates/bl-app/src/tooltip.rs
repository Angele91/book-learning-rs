//! A plain text tooltip, for buttons that show only a glyph.

use gpui::{AnyView, App, Context, IntoElement, Render, SharedString, Window, div, prelude::*};

use crate::theme::look;

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(look().sp(8.0))
            .py(look().sp(4.0))
            .rounded(look().r(4.0))
            .bg(look().raised)
            .border_1()
            .border_color(look().rule)
            .text_size(look().fs(12.0))
            .text_color(look().text)
            .child(self.0.clone())
    }
}

/// The builder `.tooltip(...)` takes, showing `text`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}
