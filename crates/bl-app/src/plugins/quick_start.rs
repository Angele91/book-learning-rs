//! Start with one key: the library's book to resume shows where it was left
//! (when, and the sentence), and Space opens it already reading.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "quick_start",
    name: "Empezar con una tecla",
    about: "En la biblioteca, espacio abre el libro que llevas y la voz empieza donde lo dejaste.",
    default_on: true,
};

/// When the book was left, in words: «hoy a las 22:10», «ayer a las 9:05»,
/// «hace 3 días».
pub fn left_when(updated_at: i64, now: i64, tz_offset_min: i64) -> String {
    let today = bl_core::stats::local_day_start(now, tz_offset_min);
    let local = updated_at + tz_offset_min * 60_000;
    let (h, m) = ((local / 3_600_000).rem_euclid(24), (local / 60_000).rem_euclid(60));
    const DAY: i64 = 86_400_000;
    if updated_at >= today {
        format!("hoy a las {h}:{m:02}")
    } else if updated_at >= today - DAY {
        format!("ayer a las {h}:{m:02}")
    } else {
        let days = (today - updated_at) / DAY + 1;
        format!("hace {days} días")
    }
}

/// The sentence the book was left at: the first of the saved paragraph,
/// cut short if long.
pub fn left_sentence(epub_path: &str, chapter: usize, block: &str) -> Option<String> {
    let epub = bl_epub::Epub::open(epub_path).ok()?;
    let ch = epub.chapter(chapter).ok()?;
    let b = bl_epub::blocks(&ch.body).into_iter().find(|b| b.anchor_id == block)?;
    let first = bl_core::speech::utterances(&b.text, false).into_iter().next()?.text;
    let short: String = first.chars().take(160).collect();
    Some(if short.len() < first.len() { format!("{}…", short.trim_end()) } else { short })
}

#[cfg(test)]
mod tests {
    use super::left_when;

    #[test]
    fn when_the_book_was_left_in_words() {
        let tz = 0;
        // 2026-12-10 12:00 UTC; the day turns at 04:00.
        let now = 1_796_904_000_000;
        assert!(left_when(now - 3_600_000, now, tz).starts_with("hoy a las "));
        assert!(left_when(now - 20 * 3_600_000, now, tz).starts_with("ayer a las "));
        assert_eq!(left_when(now - 4 * 86_400_000, now, tz), "hace 4 días");
    }
}
