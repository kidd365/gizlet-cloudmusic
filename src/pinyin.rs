use rayui::keyboard::Key;
use rayui::prelude::{Keyboard, KeyboardEvent, KeyboardMsg, TextInput};
use std::collections::HashMap;
use std::io::{self, Read};
use std::path::PathBuf;

pub const CANDIDATE_PAGE_SIZE: usize = 8;

pub struct Dictionary(HashMap<String, Vec<char>>);

impl Dictionary {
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

    pub fn lookup(&self, syllable: &str) -> &[char] {
        self.0.get(syllable).map_or(&[], Vec::as_slice)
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

    pub fn candidates<'a>(&self, dict: Option<&'a Dictionary>) -> &'a [char] {
        dict.filter(|_| self.chinese)
            .map(|d| d.lookup(&self.syllable))
            .unwrap_or(&[])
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
            KeyboardMsg::Back
            | KeyboardMsg::Key(Key::Backspace)
            | KeyboardMsg::Text(TextInput::Backspace)
                if self.syllable.pop().is_some() =>
            {
                self.page = 0;
                None
            }
            KeyboardMsg::Text(TextInput::Submit) if !self.syllable.is_empty() => {
                if let Some(ch) = self
                    .candidates(dict)
                    .get(self.page * CANDIDATE_PAGE_SIZE)
                    .copied()
                {
                    self.commit(ch);
                }
                None
            }
            KeyboardMsg::Key(Key::Done) if !self.syllable.is_empty() => None,
            KeyboardMsg::Key(Key::Shift) => {
                self.chinese = !self.chinese;
                self.syllable.clear();
                self.page = 0;
                None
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
