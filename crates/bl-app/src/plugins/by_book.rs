//! Exercises grouped by book: the due ideas of one book come together, the
//! book with the most urgent idea first, instead of books mixed turn by
//! turn. The study screen says which book it is on.

use super::Manifest;

pub const MANIFEST: Manifest = Manifest {
    id: "by_book",
    name: "Agrupar por libro",
    about: "En el estudio, los ejercicios de un mismo libro van juntos (primero el libro con lo más urgente) en vez de mezclados.",
    default_on: false,
};

/// `queue` with each book's ideas together (`book` says an idea's book),
/// books in the order their first idea came, each book's ideas in the order
/// they had.
pub fn group<T>(queue: Vec<T>, book: impl Fn(&T) -> &str) -> Vec<T> {
    let mut books: Vec<String> = Vec::new();
    for c in &queue {
        if !books.iter().any(|b| b == book(c)) {
            books.push(book(c).to_string());
        }
    }
    let mut out = Vec::with_capacity(queue.len());
    let mut rest = queue;
    for b in books {
        let (mine, others): (Vec<T>, Vec<T>) = rest.into_iter().partition(|c| book(c) == b);
        out.extend(mine);
        rest = others;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_books_ideas_come_together_in_their_order() {
        let queue = vec![("1", "b"), ("2", "a"), ("3", "b"), ("4", "a"), ("5", "c")];
        let ids: Vec<&str> = group(queue, |c| c.1).into_iter().map(|c| c.0).collect();
        assert_eq!(ids, ["1", "3", "2", "4", "5"]);
    }
}
