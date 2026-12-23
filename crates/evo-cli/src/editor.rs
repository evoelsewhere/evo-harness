//! The text a person writes in the input box: several lines and a cursor.

use unicode_width::UnicodeWidthChar;

#[derive(Default, Clone)]
pub struct Editor {
    text: Vec<char>,
    at: usize,
}

fn columns(c: char) -> usize {
    c.width().unwrap_or(0)
}

impl Editor {
    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.chars().collect();
        self.at = self.text.len();
    }

    /// Take the text out.
    pub fn take(&mut self) -> String {
        self.at = 0;
        std::mem::take(&mut self.text).into_iter().collect()
    }

    pub fn insert(&mut self, text: &str) {
        let text = crate::text::clean(&text.replace("\r\n", "\n").replace('\r', "\n"));
        let new: Vec<char> = text.replace('\t', "    ").chars().collect();
        let count = new.len();
        self.text.splice(self.at..self.at, new);
        self.at += count;
    }

    pub fn left(&mut self) {
        self.at = self.at.saturating_sub(1);
    }

    pub fn right(&mut self) {
        self.at = (self.at + 1).min(self.text.len());
    }

    fn line_start(&self) -> usize {
        let before = self.text[..self.at].iter().rposition(|c| *c == '\n');
        before.map_or(0, |at| at + 1)
    }

    fn line_end(&self) -> usize {
        let after = self.text[self.at..].iter().position(|c| *c == '\n');
        after.map_or(self.text.len(), |at| self.at + at)
    }

    pub fn home(&mut self) {
        self.at = self.line_start();
    }

    pub fn end(&mut self) {
        self.at = self.line_end();
    }

    fn word_before(&self) -> usize {
        let mut at = self.at;
        while at > 0 && self.text[at - 1].is_whitespace() {
            at -= 1;
        }
        while at > 0 && !self.text[at - 1].is_whitespace() {
            at -= 1;
        }
        at
    }

    pub fn word_left(&mut self) {
        self.at = self.word_before();
    }

    pub fn word_right(&mut self) {
        while self.at < self.text.len() && self.text[self.at].is_whitespace() {
            self.at += 1;
        }
        while self.at < self.text.len() && !self.text[self.at].is_whitespace() {
            self.at += 1;
        }
    }

    fn cut(&mut self, from: usize, to: usize) {
        self.text.drain(from..to);
        self.at = from;
    }

    pub fn backspace(&mut self) {
        self.cut(self.at.saturating_sub(1), self.at);
    }

    pub fn delete(&mut self) {
        self.cut(self.at, (self.at + 1).min(self.text.len()));
    }

    pub fn delete_word(&mut self) {
        self.cut(self.word_before(), self.at);
    }

    pub fn delete_to_start(&mut self) {
        self.cut(self.line_start(), self.at);
    }

    pub fn delete_to_end(&mut self) {
        self.cut(self.at, self.line_end());
    }

    /// The word that ends at the cursor, when it starts with `mark`.
    pub fn word(&self, mark: char) -> Option<String> {
        let start = self.word_before();
        let word = &self.text[start..self.at];
        let whole = word.first() == Some(&mark) && !word.iter().any(|c| c.is_whitespace());
        whole.then(|| word.iter().collect())
    }

    /// Put `text` in the place of the word that ends at the cursor.
    pub fn replace_word(&mut self, text: &str) {
        self.delete_word();
        self.insert(text);
    }

    /// Where each row starts when the text is `width` wide, and the row and
    /// column of the cursor.
    fn layout(&self, width: usize) -> (Vec<(usize, usize)>, (usize, usize)) {
        let mut rows = Vec::new();
        let (mut start, mut used, mut cursor) = (0, 0, (0, 0));
        for at in 0..=self.text.len() {
            let c = self.text.get(at).copied();
            let size = c.filter(|c| *c != '\n').map_or(0, columns);
            if used + size > width || (at == self.text.len() && used >= width) {
                rows.push((start, at));
                (start, used) = (at, 0);
            }
            if at == self.at {
                cursor = (rows.len(), used);
            }
            if c == Some('\n') {
                rows.push((start, at));
                (start, used) = (at + 1, 0);
            } else {
                used += size;
            }
        }
        rows.push((start, self.text.len()));
        (rows, cursor)
    }

    /// The rows to show, and the row and column of the cursor.
    pub fn rows(&self, width: usize) -> (Vec<String>, (usize, usize)) {
        let (rows, cursor) = self.layout(width);
        let text = |(from, to): &(usize, usize)| self.text[*from..*to].iter().collect();
        (rows.iter().map(text).collect(), cursor)
    }

    /// Move the cursor by one row; `false` when there is none.
    pub fn up_or_down(&mut self, down: bool, width: usize) -> bool {
        let (rows, (row, column)) = self.layout(width);
        let next = if down { row + 1 } else { row.wrapping_sub(1) };
        let Some(&(start, end)) = rows.get(next) else {
            return false;
        };
        let mut used = 0;
        self.at = start;
        while self.at < end && used + columns(self.text[self.at]) <= column {
            used += columns(self.text[self.at]);
            self.at += 1;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(text: &str) -> Editor {
        let mut editor = Editor::default();
        editor.insert(text);
        editor
    }

    #[test]
    fn words_and_lines_are_cut_at_the_cursor() {
        let mut editor = with("fix the bug\nnow");
        editor.delete_word();
        assert_eq!(editor.text(), "fix the bug\n");
        editor.left();
        editor.word_left();
        editor.delete_to_end();
        assert_eq!(editor.text(), "fix the \n");
        editor.delete_to_start();
        assert_eq!(editor.text(), "\n");
        editor.backspace();
        editor.delete();
        editor.delete();
        assert!(editor.is_empty());
    }

    #[test]
    fn rows_wrap_and_the_cursor_follows() {
        let mut editor = with("abcdef\n日本");
        assert_eq!(
            editor.rows(4),
            (
                vec!["abcd".into(), "ef".into(), "日本".into(), "".into()],
                (3, 0)
            )
        );
        assert_eq!(editor.rows(9).1, (1, 4));
        assert!(editor.up_or_down(false, 9));
        assert_eq!(editor.rows(9).1, (0, 4));
        assert!(!editor.up_or_down(false, 9));
        assert!(editor.up_or_down(true, 9) && !editor.up_or_down(true, 9));
    }

    #[test]
    fn a_word_after_a_mark_is_found_and_replaced() {
        let mut editor = with("look at @src/ma");
        assert_eq!(editor.word('@').as_deref(), Some("@src/ma"));
        assert_eq!(editor.word('/'), None);
        editor.replace_word("src/main.rs ");
        assert_eq!(editor.text(), "look at src/main.rs ");
        assert_eq!(editor.word('@'), None);
    }

    #[test]
    fn pasted_text_has_no_control_codes() {
        assert_eq!(with("a\r\nb\u{1b}[31m\tc").text(), "a\nb[31m    c");
    }
}
