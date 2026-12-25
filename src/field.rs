//! A one-line text box, behaving like Windows': selected on opening, so typing replaces.

#[derive(Clone)]
pub struct Field {
    pub text: String,
    /// Position in characters, not bytes.
    pub caret: usize,
    /// Everything is selected.
    pub all: bool,
}

impl Field {
    pub fn new(text: String) -> Field {
        let caret = text.chars().count();
        Field { text, caret, all: true }
    }

    fn byte(&self, at: usize) -> usize {
        self.text.char_indices().nth(at).map_or(self.text.len(), |c| c.0)
    }

    pub fn before_caret(&self) -> &str {
        &self.text[..self.byte(self.caret)]
    }

    fn drop_selection(&mut self) -> bool {
        if !std::mem::take(&mut self.all) {
            return false;
        }
        self.text.clear();
        self.caret = 0;
        true
    }

    /// Typed or pasted text; control characters are left out and `max` characters kept.
    pub fn insert(&mut self, s: &str, max: usize) {
        let mut clean = s.chars().filter(|c| !c.is_control()).peekable();
        if clean.peek().is_none() {
            return;
        }
        self.drop_selection();
        for c in clean {
            if self.text.chars().count() >= max {
                break;
            }
            let at = self.byte(self.caret);
            self.text.insert(at, c);
            self.caret += 1;
        }
    }

    pub fn backspace(&mut self) {
        if !self.drop_selection() && self.caret > 0 {
            self.caret -= 1;
            let at = self.byte(self.caret);
            self.text.remove(at);
        }
    }

    pub fn delete(&mut self) {
        if !self.drop_selection() && self.caret < self.text.chars().count() {
            let at = self.byte(self.caret);
            self.text.remove(at);
        }
    }

    pub fn left(&mut self) {
        self.caret = if std::mem::take(&mut self.all) { 0 } else { self.caret.saturating_sub(1) };
    }

    pub fn right(&mut self) {
        let len = self.text.chars().count();
        self.caret = if std::mem::take(&mut self.all) { len } else { (self.caret + 1).min(len) };
    }

    pub fn home(&mut self) {
        (self.all, self.caret) = (false, 0);
    }

    pub fn end(&mut self) {
        (self.all, self.caret) = (false, self.text.chars().count());
    }

    pub fn select_all(&mut self) {
        (self.all, self.caret) = (true, self.text.chars().count());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_like_a_windows_text_box() {
        let mut f = Field::new("عکس".into());
        f.insert("a", 10);
        assert_eq!(f.text, "a");
        f.insert("bc\r\n", 10);
        f.left();
        f.backspace();
        assert_eq!((f.text.as_str(), f.before_caret()), ("ac", "a"));
        f.delete();
        f.home();
        f.insert("نگاه", 4);
        assert_eq!(f.text, "نگاa");
        f.select_all();
        f.backspace();
        assert_eq!(f.text, "");
    }
}
