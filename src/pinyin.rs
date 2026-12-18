use rayui::keyboard::Key;
use rayui::prelude::{Keyboard, KeyboardEvent, KeyboardMsg, TextInput};
use std::collections::{HashMap, HashSet};
use std::io::{self, Read};
use std::path::PathBuf;

pub const CANDIDATE_PAGE_SIZE: usize = 7;

pub struct Dictionary(HashMap<String, Vec<char>>);

impl Dictionary {
    pub fn initials(&self) -> HashMap<char, HashSet<char>> {
        let mut reverse = HashMap::<char, HashSet<char>>::new();
        for (key, characters) in &self.0 {
            if let Some(initial) = key.chars().next() {
                for character in characters {
                    reverse.entry(*character).or_default().insert(initial);
                }
            }
        }
        reverse
    }
    pub fn load() -> io::Result<Self> {
        let mut file = std::env::var_os("GIZLET_APP_DIR")
            .and_then(|dir| std::fs::File::open(PathBuf::from(dir).join("pinyin.tsv")).ok());
        if file.is_none() {
            if let Ok(exe) = std::env::current_exe() {
                if let Some(exe_dir) = exe.parent() {
                    file = std::fs::File::open(exe_dir.join("pinyin.tsv"))
                        .ok()
                        .or_else(|| {
                            exe_dir
                                .parent()
                                .and_then(|parent| std::fs::File::open(parent.join("pinyin.tsv")).ok())
                        });
                }
            }
        }
        let file = file
            .or_else(|| std::fs::File::open("build/pinyin.tsv").ok())
            .or_else(|| std::fs::File::open("pinyin.tsv").ok())
            .ok_or(io::ErrorKind::NotFound)?;
        let mut bytes = Vec::with_capacity(64 * 1024);
        file.take(320 * 1024).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let mut syllables = HashMap::with_capacity(512);
        for line in text.lines().take(600) {
            if let Some((key, characters)) = line.split_once('\t') {
                syllables.insert(key.to_owned(), characters.chars().take(150).collect());
            }
        }
        if syllables.is_empty() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Self(syllables))
    }

    #[cfg(test)]
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        let map = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), v.chars().collect()))
            .collect();
        Self(map)
    }

    pub fn lookup_candidates(&self, syllable: &str) -> Vec<char> {
        if syllable.is_empty() {
            return Vec::new();
        }
        if let Some(exact) = self.0.get(syllable) {
            return exact.clone();
        }
        let mut matches: Vec<(&String, &Vec<char>)> = self
            .0
            .iter()
            .filter(|(k, _)| k.starts_with(syllable))
            .collect();
        matches.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));

        let mut out = Vec::with_capacity(48);
        let mut seen = HashSet::new();
        for (_, chars) in matches.into_iter().take(8) {
            for &ch in chars.iter().take(12) {
                if seen.insert(ch) {
                    out.push(ch);
                    if out.len() >= 48 {
                        return out;
                    }
                }
            }
        }
        out
    }
}

pub struct SearchEditor {
    pub keys: Keyboard,
    pub chinese: bool,
    pub syllable: String,
    pub page: usize,
}

impl SearchEditor {
    pub fn new(initial_text: String, chinese: bool) -> Self {
        Self {
            keys: Keyboard::new("", initial_text).max_len(80),
            chinese,
            syllable: String::new(),
            page: 0,
        }
    }

    pub fn candidates(&self, dict: Option<&Dictionary>) -> Vec<char> {
        dict.filter(|_| self.chinese)
            .map(|d| d.lookup_candidates(&self.syllable))
            .unwrap_or_default()
    }

    pub fn toggle_mode(&mut self) {
        if self.chinese && !self.syllable.is_empty() {
            self.commit_raw_syllable();
        }
        self.chinese = !self.chinese;
        self.keys.symbols = false;
        self.keys.shift = false;
        self.syllable.clear();
        self.page = 0;
    }

    pub fn commit_raw_syllable(&mut self) {
        let raw = std::mem::take(&mut self.syllable);
        for ch in raw.chars() {
            self.keys.type_char(ch);
        }
        self.page = 0;
    }

    pub fn clear_all(&mut self) {
        self.keys.text.clear();
        self.syllable.clear();
        self.page = 0;
    }

    pub fn handle(
        &mut self,
        msg: KeyboardMsg,
        dict: Option<&Dictionary>,
    ) -> Option<KeyboardEvent> {
        match msg {
            KeyboardMsg::Key(Key::Char(ch)) | KeyboardMsg::Text(TextInput::Char(ch))
                if self.chinese && !self.keys.symbols && ch.is_ascii_alphabetic() =>
            {
                if self.syllable.len() < 7 {
                    self.syllable.push(ch.to_ascii_lowercase());
                    self.page = 0;
                }
                None
            }
            KeyboardMsg::Key(Key::Shift) => {
                if self.keys.symbols {
                    self.keys.symbols = false;
                    self.keys.shift = false;
                } else if self.chinese {
                    self.toggle_mode();
                } else {
                    self.keys.shift = !self.keys.shift;
                }
                None
            }
            KeyboardMsg::Key(Key::Symbols) => {
                if !self.syllable.is_empty() {
                    self.commit_raw_syllable();
                }
                self.keys.symbols = !self.keys.symbols;
                self.keys.shift = false;
                None
            }
            KeyboardMsg::Key(Key::Space) => {
                if self.chinese && !self.syllable.is_empty() {
                    let cands = self.candidates(dict);
                    if let Some(&ch) = cands.get(self.page * CANDIDATE_PAGE_SIZE) {
                        self.commit(ch);
                    } else {
                        self.commit_raw_syllable();
                    }
                } else {
                    self.keys.type_char(' ');
                }
                None
            }
            KeyboardMsg::Key(Key::Backspace) | KeyboardMsg::Text(TextInput::Backspace) => {
                if self.syllable.pop().is_some() {
                    self.page = 0;
                } else {
                    self.keys.text.pop();
                }
                None
            }
            KeyboardMsg::Back => Some(KeyboardEvent::Cancel),
            KeyboardMsg::Key(Key::Done) | KeyboardMsg::Text(TextInput::Submit) => {
                if !self.syllable.is_empty() {
                    if self.chinese {
                        let cands = self.candidates(dict);
                        if let Some(&ch) = cands.get(self.page * CANDIDATE_PAGE_SIZE) {
                            self.commit(ch);
                        } else {
                            self.commit_raw_syllable();
                        }
                    } else {
                        self.commit_raw_syllable();
                    }
                }
                Some(KeyboardEvent::Submit(self.keys.text.clone()))
            }
            other => self.keys.update(other),
        }
    }

    pub fn commit(&mut self, ch: char) {
        self.keys.type_char(ch);
        self.syllable.clear();
        self.page = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinyin_exact_and_prefix_candidates_and_commit() {
        let dict = Dictionary::from_pairs(&[
            ("zhou", "周洲州舟"),
            ("zhong", "中钟重众"),
            ("jie", "杰姐接节"),
        ]);
        let mut ed = SearchEditor::new(String::new(), true);
        for ch in ['z', 'h'] {
            ed.handle(KeyboardMsg::Key(Key::Char(ch)), Some(&dict));
        }
        assert_eq!(ed.syllable, "zh");
        let prefix = ed.candidates(Some(&dict));
        assert!(prefix.contains(&'周') && prefix.contains(&'中'));

        for ch in ['o', 'u'] {
            ed.handle(KeyboardMsg::Key(Key::Char(ch)), Some(&dict));
        }
        let exact = ed.candidates(Some(&dict));
        assert_eq!(exact[0], '周');

        // Space commits first candidate
        ed.handle(KeyboardMsg::Key(Key::Space), Some(&dict));
        assert_eq!(ed.keys.text, "周");
        assert!(ed.syllable.is_empty());

        // Direct candidate commit
        for ch in ['j', 'i', 'e'] {
            ed.handle(KeyboardMsg::Key(Key::Char(ch)), Some(&dict));
        }
        let jie_cands = ed.candidates(Some(&dict));
        ed.commit(jie_cands[0]);
        assert_eq!(ed.keys.text, "周杰");
    }

    #[test]
    fn english_mode_lowercase_uppercase_and_symbols() {
        let dict = Dictionary::from_pairs(&[("jay", "嗯")]);
        let mut ed = SearchEditor::new(String::new(), true);

        // Shift in Chinese mode switches to English cleanly
        ed.handle(KeyboardMsg::Key(Key::Shift), Some(&dict));
        assert!(!ed.chinese);

        // Shift in English mode toggles uppercase for next letter
        ed.handle(KeyboardMsg::Key(Key::Shift), Some(&dict));
        assert!(ed.keys.shift);
        for row in ed.keys.rows() {
            if let Some(Key::Char(c)) = row.iter().find(|k| matches!(k, Key::Char('J'))) {
                ed.handle(KeyboardMsg::Key(Key::Char(*c)), Some(&dict));
                break;
            }
        }
        assert!(!ed.keys.shift);
        ed.handle(KeyboardMsg::Key(Key::Char('a')), Some(&dict));
        ed.handle(KeyboardMsg::Key(Key::Char('y')), Some(&dict));
        ed.handle(KeyboardMsg::Key(Key::Space), Some(&dict));
        ed.handle(KeyboardMsg::Key(Key::Symbols), Some(&dict));
        ed.handle(KeyboardMsg::Key(Key::Char('!')), Some(&dict));

        let ev = ed.handle(KeyboardMsg::Key(Key::Done), Some(&dict));
        assert_eq!(ev, Some(KeyboardEvent::Submit("Jay !".into())));
    }

    #[test]
    fn shift_flushes_pending_syllable_when_switching_to_english() {
        let mut ed = SearchEditor::new(String::new(), true);
        for ch in ['t', 'a', 'y'] {
            ed.handle(KeyboardMsg::Key(Key::Char(ch)), None);
        }
        ed.toggle_mode();
        assert!(!ed.chinese);
        assert_eq!(ed.keys.text, "tay");
        assert!(ed.syllable.is_empty());
    }

    #[test]
    fn back_cancels_with_pending_pinyin() {
        let mut editor = SearchEditor::new("原词".into(), true);
        editor.syllable = "zhou".into();
        assert_eq!(editor.handle(KeyboardMsg::Back, None), Some(KeyboardEvent::Cancel));
        assert_eq!(editor.keys.text, "原词");
    }

    #[test]
    fn back_cancels_when_syllable_empty_without_deleting_text() {
        let mut ed = SearchEditor::new("周杰伦".into(), true);
        let ev = ed.handle(KeyboardMsg::Back, None);
        assert_eq!(ev, Some(KeyboardEvent::Cancel));
        assert_eq!(ed.keys.text, "周杰伦");
    }
}
