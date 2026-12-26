//! The words of a summary or an entry, and the slips the standard names.
//! Each slip is advice: a pattern cannot tell an internal path from a file
//! users have, so a person decides.

use std::sync::LazyLock;

use regex::Regex;

/// The words of one block. Code, link targets and comments do not count as
/// words, so a full stop or a number sign in them means nothing.
#[derive(Debug)]
pub(super) struct Prose {
    /// The first line, counted from 1.
    pub line: usize,
    /// How many lines of text it has.
    pub lines: usize,
    pieces: Vec<Piece>,
    /// The next words are an address in `<...>`.
    skip: bool,
}

#[derive(Debug)]
struct Piece {
    line: usize,
    kind: Kind,
    text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Words,
    Code,
    Gap,
}

/// One slip, where it stands and the correct form.
#[derive(Debug)]
pub(super) struct Slip {
    pub line: usize,
    pub what: String,
    pub form: &'static str,
}

static ADDRESS: LazyLock<Regex> = LazyLock::new(|| pattern(r"https?://\S+"));
static RECORD: LazyLock<Regex> = LazyLock::new(|| pattern(r"\b(?:TSK|EPC|SPC|ADR)-\d+\b"));
static REQUEST: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?:^|[\s(\[,;])([#!]\d+)\b"));
/// A path to a file of source code, or into a folder that holds it. A path
/// that starts with a dot, such as `.codeflow/ci-setup.sh`, is a setting.
static SOURCE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?:^|[\s(\[,;])(",
        r"(?:crates|internal|pkg|src)/[\w./-]*\w",
        r"|(?:[\w@-][\w.@-]*/)+[\w.-]+\.",
        r"(?:c|cc|cpp|cs|go|h|java|js|jsx|kt|mjs|php|py|rb|rs|sh|swift|ts|tsx)",
        r")(?:$|[^\w/])",
    ))
});

fn pattern(text: &str) -> Regex {
    Regex::new(text).expect("static pattern")
}

/// Short forms whose full stop ends no sentence.
const SHORT_FORMS: [&str; 6] = ["e.g.", "i.e.", "etc.", "vs.", "cf.", "approx."];

impl Prose {
    pub fn new(line: usize, lines: usize) -> Self {
        Self {
            line,
            lines,
            pieces: Vec::new(),
            skip: false,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.iter().all(|piece| piece.kind == Kind::Gap)
    }

    /// Whether it says anything: a letter or a digit, inline code or an
    /// address.
    pub fn has_text(&self) -> bool {
        self.pieces.iter().any(|piece| match piece.kind {
            Kind::Words => piece.text.chars().any(char::is_alphanumeric),
            Kind::Code => true,
            Kind::Gap => false,
        })
    }

    pub fn address(&mut self) {
        self.skip = true;
    }

    pub fn words(&mut self, line: usize, text: &str) {
        if std::mem::take(&mut self.skip) {
            return self.push(line, Kind::Code, "");
        }
        // Markdown hands over one run of words in several parts, for
        // example at an underscore; a pattern must see it whole.
        match self.pieces.last_mut() {
            Some(last) if last.kind == Kind::Words => last.text.push_str(text),
            _ => self.push(line, Kind::Words, text),
        }
    }

    pub fn code(&mut self, line: usize, text: &str) {
        self.push(line, Kind::Code, text);
    }

    pub fn gap(&mut self) {
        self.push(self.line, Kind::Gap, "");
    }

    fn push(&mut self, line: usize, kind: Kind, text: &str) {
        self.pieces.push(Piece {
            line,
            kind,
            text: text.to_string(),
        });
    }

    /// How many sentences the text has. A sentence ends at `.`, `!` or `?`
    /// before a space and a word that does not start in lower case.
    pub fn sentences(&self) -> usize {
        let mut text = String::new();
        for piece in &self.pieces {
            match piece.kind {
                Kind::Words => text.push_str(&piece.text),
                Kind::Code => text.push('X'),
                Kind::Gap => text.push(' '),
            }
        }
        let words: Vec<&str> = text.split_whitespace().collect();
        let ends = words
            .iter()
            .enumerate()
            .filter(|(at, word)| {
                let bare = word.trim_end_matches(['"', '\'', ')', ']']);
                let short =
                    SHORT_FORMS.contains(&bare.trim_start_matches('(').to_lowercase().as_str());
                let next = words.get(at + 1);
                bare.ends_with(['.', '!', '?'])
                    && next.is_some_and(|next| {
                        !short
                            && next
                                .trim_start_matches(['"', '\'', '(', '['])
                                .starts_with(|c: char| !c.is_lowercase())
                    })
            })
            .count();
        ends + usize::from(!words.is_empty())
    }

    /// Every kind of slip in the text, each once, at its first place.
    pub fn slips(&self) -> Vec<Slip> {
        let mut slips = Vec::new();
        let mut once = |line: usize, form: &'static str, what: String| {
            if !slips.iter().any(|slip: &Slip| slip.form == form) {
                slips.push(Slip { line, what, form });
            }
        };
        for piece in self.pieces.iter().filter(|piece| piece.kind != Kind::Gap) {
            let text = ADDRESS.replace_all(&piece.text, "");
            let words = piece.kind == Kind::Words;
            let number = RECORD
                .find(&text)
                .or_else(|| REQUEST.captures(&text).filter(|_| words)?.get(1));
            if let Some(number) = number {
                once(
                    piece.line,
                    "leave the number out; say what a user notices",
                    format!("the number `{}`", number.as_str()),
                );
            }
            if let Some(path) = SOURCE_PATH.captures(&text).and_then(|found| found.get(1)) {
                once(
                    piece.line,
                    "leave the path out; name the command, the setting or what a user sees",
                    format!("the source code path `{}`", path.as_str()),
                );
            }
            if words && has_dash(&text) {
                once(
                    piece.line,
                    "write a comma, a colon or a full stop instead",
                    "a dash".into(),
                );
            }
        }
        slips
    }
}

/// An em dash, or an en dash that does not stand between two numbers.
fn has_dash(text: &str) -> bool {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    text.char_indices().any(|(at, c)| match c {
        '\u{2014}' => true,
        '\u{2013}' => {
            let after = at + c.len_utf8();
            !(digit(text[..at].chars().next_back()) && digit(text[after..].chars().next()))
        }
        _ => false,
    })
}
