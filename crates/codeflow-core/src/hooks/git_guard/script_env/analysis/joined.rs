//! The texts a program puts together from the literals it spells (TSK-1766).
//!
//! The tokens say what stands in front of a literal: the operator, the
//! argument list or the method that joins it to something. Known pieces are
//! put together in order, a format's fields filled first. A piece that
//! follows a value the text does not give is shown behind the substitution
//! placeholder, so the caller judges it by its names. The arguments
//! of one call are read as joined in their order.
//!
//! A guard does not replace reading a command.

use super::{collect_script_aliases, next_non_nl, prev_non_nl};
use super::{tokenize_non_shell, NonShellLang, NsToken};
use crate::hooks::git_target::SUBSTITUTED;
use std::collections::{HashMap, HashSet};

/// Longer than any protected name, so a run of pieces read this far back
/// holds a name that ends in its last piece.
const LONGEST_NAME: usize = 40;

/// The most fields of one format that are filled.
const MOST_FIELDS: usize = 16;

/// Calls that only print what they are given.
const PRINTS: &[&str] = &["print", "puts", "log"];

/// Calls that replace a pattern in a text: Python's `str.replace`, `re.sub`
/// and `re.subn`, JavaScript's `replace` and `replaceAll`, Ruby's `sub` and
/// `gsub`. Their first argument is the pattern and their second the
/// replacement.
const SUBSTITUTES: &[&str] = &["replace", "replaceAll", "sub", "subn", "gsub"];

/// What a literal is joined to.
enum Before {
    /// Nothing: the literal stands on its own.
    Nothing,
    /// The literal at this token, directly or as the argument before.
    Piece { at: usize, argument: bool },
    /// A value the text does not give.
    Unknown,
    /// A method of some value, or a function the program defines, is given
    /// the literal alone. It may join it to anything.
    Handed,
}

struct Program {
    tokens: Vec<NsToken>,
    /// The bracket each token stands in.
    inside: Vec<Option<usize>>,
    /// Where each opening bracket closes; the end of the tokens elsewhere.
    close: Vec<usize>,
    strings: HashMap<String, String>,
    /// The names of the functions and values the program defines.
    defined: HashSet<String>,
}

/// The texts `code` puts together, in Python's and in JavaScript's reading.
/// The first also reads Perl and Ruby.
pub(crate) fn joined_texts(code: &str) -> Vec<String> {
    let mut texts = Vec::new();
    for lang in [NonShellLang::Python, NonShellLang::JavaScript] {
        Program::read(code, lang).joined(&mut texts);
    }
    texts.sort();
    texts.dedup();
    texts
}

impl Program {
    fn read(code: &str, lang: NonShellLang) -> Self {
        let tokens = tokenize_non_shell(code, lang);
        let mut open = Vec::new();
        let mut inside = Vec::with_capacity(tokens.len());
        let mut close = vec![tokens.len(); tokens.len()];
        for (at, token) in tokens.iter().enumerate() {
            if matches!(token, NsToken::Punct(')' | ']' | '}')) {
                if let Some(opened) = open.pop() {
                    close[opened] = at;
                }
            }
            inside.push(open.last().copied());
            if matches!(token, NsToken::Punct('(' | '[' | '{')) {
                open.push(at);
            }
        }
        let strings = collect_script_aliases(&tokens).strings;
        let mut program = Self {
            tokens,
            inside,
            close,
            strings,
            defined: HashSet::new(),
        };
        program.defined = (0..program.tokens.len())
            .filter(|at| {
                program.is(at + 1, '=')
                    || *at > 0 && matches!(program.ident(at - 1), Some("def" | "function" | "sub"))
            })
            .filter_map(|at| program.ident(at).map(str::to_string))
            .collect();
        program
    }

    fn joined(&self, texts: &mut Vec<String>) {
        for at in 0..self.tokens.len() {
            let Some(last) = self.text(at) else { continue };
            if self.inside[at].is_some_and(|open| self.prints(open)) {
                continue;
            }
            let limit = last.len() + LONGEST_NAME;
            let mut text = last;
            let mut first = at;
            for _ in 0..LONGEST_NAME {
                if text.len() > limit {
                    break;
                }
                match self.before(first) {
                    Before::Nothing => break,
                    // Without a slash in front, the text only ends the last
                    // name of the unknown value, and is read as it stands.
                    Before::Unknown => {
                        if text.starts_with('/') {
                            text.insert(0, SUBSTITUTED);
                        }
                        break;
                    }
                    // Read behind an unknown value when it looks like a path.
                    Before::Handed => {
                        if text.starts_with('/') && text[1..].contains(['/', '.']) {
                            text.insert(0, SUBSTITUTED);
                        }
                        break;
                    }
                    Before::Piece { at, argument } => {
                        if argument {
                            texts.push(text.clone());
                        }
                        text.insert_str(0, &self.text(at).unwrap_or_default());
                        first = at;
                    }
                }
            }
            texts.push(text);
        }
    }

    fn is(&self, at: usize, punct: char) -> bool {
        self.tokens.get(at) == Some(&NsToken::Punct(punct))
    }

    fn ident(&self, at: usize) -> Option<&str> {
        match self.tokens.get(at)? {
            NsToken::Ident(name) => Some(name),
            _ => None,
        }
    }

    /// The text of a literal, or of a name the program gives one.
    fn spelled(&self, at: usize) -> Option<&str> {
        match self.tokens.get(at)? {
            NsToken::Str { value, .. } => Some(value),
            NsToken::Ident(name) => {
                let attribute = at > 0 && self.is(at - 1, '.');
                let used = !self.is(at + 1, '=') && !self.is(at + 1, '(');
                (used && !attribute)
                    .then(|| self.strings.get(name).map(String::as_str))
                    .flatten()
            }
            _ => None,
        }
    }

    /// [`Self::spelled`] with its escapes decoded and its fields filled.
    fn text(&self, at: usize) -> Option<String> {
        let mut text = self.spelled(at)?.to_string();
        // Only a character given by its number can add to a name. A letter
        // escape is left as written, as in a search pattern.
        let numbered = |rest: &str| {
            rest.starts_with(['x', 'u', 'U'])
                || rest.len() > 2 && rest.bytes().take(3).all(|b| matches!(b, b'0'..=b'7'))
        };
        if text.split('\\').skip(1).any(numbered) {
            // The shared reader stops at a quote, which no protected name holds.
            text = text
                .split('\'')
                .map(|part| crate::hooks::git_guard::ansi_c_text(&mut part.chars()))
                .collect::<Vec<_>>()
                .join("'");
        }
        Some(self.filled(at, &text))
    }

    /// `text` with each field replaced by the literal that fills it, or by
    /// the placeholder.
    fn filled(&self, at: usize, text: &str) -> String {
        let template = matches!(
            self.tokens[at],
            NsToken::Str {
                is_fstring: true,
                ..
            } | NsToken::Str {
                is_backtick: true,
                ..
            }
        );
        let braces = template || self.ident(at + 2) == Some("format");
        if !(braces && text.contains('{') || text.contains('%')) {
            return text.to_string();
        }
        let arguments = self.arguments(at);
        let mut next = arguments.iter();
        let mut out = String::new();
        let mut rest = text;
        while let Some(found) = rest.find(['{', '%', '$']) {
            out.push_str(&rest[..found]);
            rest = &rest[found..];
            let opened = rest.strip_prefix("${").or_else(|| rest.strip_prefix('{'));
            let field = opened.filter(|_| braces).and_then(|r| r.split_once('}'));
            let percent = rest
                .strip_prefix('%')
                .filter(|r| r.starts_with(|c: char| c.is_ascii_alphabetic()));
            let mut unknown = SUBSTITUTED.to_string();
            let value = if let Some((name, after)) = field {
                rest = after;
                // `{a!s}` and `{a:>5}` name `a`.
                let name = name.split(['!', ':']).next().unwrap_or(name);
                let quoted = ['\'', '"']
                    .iter()
                    .find_map(|q| name.strip_prefix(*q)?.strip_suffix(*q));
                if quoted.is_some() {
                    quoted
                } else if name.is_empty() {
                    next.next().copied().flatten()
                } else if let Ok(index) = name.parse::<usize>() {
                    arguments.get(index).copied().flatten()
                } else {
                    self.strings.get(name).map(String::as_str)
                }
            } else if let Some(after) = percent {
                rest = &after[1..];
                if !rest.starts_with('/') {
                    unknown = format!("%{}", &after[..1]);
                }
                next.next().copied().flatten()
            } else {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
                continue;
            };
            out.push_str(value.unwrap_or(&unknown));
        }
        out + rest
    }

    /// The arguments that fill the format at `at`, `None` for one the text
    /// does not give.
    fn arguments(&self, at: usize) -> Vec<Option<&str>> {
        let start = at + 1;
        let (from, end) = if self.is(start, '(') {
            (start + 1, self.close[start])
        } else if self.is(start, '.') && self.is(start + 2, '(') {
            (start + 3, self.close[start + 2])
        } else if self.is(start, ',') {
            let open = self.inside[at];
            (
                start + 1,
                open.map_or(self.tokens.len(), |open| self.close[open]),
            )
        } else {
            return vec![self.spelled(start)];
        };
        let depth = self.inside.get(from).copied().flatten();
        let mut found = Vec::new();
        let mut first = from;
        for comma in from..=end {
            let ends = comma == end || self.is(comma, ',') && self.inside[comma] == depth;
            if ends && first < comma {
                let only = next_non_nl(&self.tokens, first).filter(|only| {
                    next_non_nl(&self.tokens, only + 1).is_none_or(|next| next >= comma)
                });
                found.push(only.and_then(|only| self.spelled(only)));
            }
            if found.len() == MOST_FIELDS {
                break;
            }
            if ends {
                first = comma + 1;
            }
        }
        found
    }

    /// Whether the bracket at `open` holds the arguments of a call that only
    /// prints them, in a program that gives the name no other meaning.
    fn prints(&self, open: usize) -> bool {
        self.is(open, '(')
            && prev_non_nl(&self.tokens, open)
                .and_then(|at| self.ident(at))
                .is_some_and(|name| PRINTS.contains(&name) && !self.defined.contains(name))
    }

    fn before(&self, literal: usize) -> Before {
        let mut at = literal;
        // The tag of a template (`String.raw`) is part of its literal.
        if matches!(
            self.tokens[at],
            NsToken::Str {
                is_backtick: true,
                ..
            }
        ) {
            while at > 0 && self.ident(at - 1).is_some() {
                at -= 1;
                if at > 0 && self.is(at - 1, '.') {
                    at -= 1;
                }
            }
        }
        loop {
            let Some(prev) = prev_non_nl(&self.tokens, at) else {
                return Before::Nothing;
            };
            match &self.tokens[prev] {
                // Two literals next to each other, in one statement.
                NsToken::Str { .. } if prev + 1 == at || self.inside[at].is_some() => {
                    return Before::Piece {
                        at: prev,
                        argument: false,
                    };
                }
                NsToken::Punct('+' | '.') | NsToken::Append => return self.value(prev, false),
                NsToken::Punct('=') if prev > 0 => match &self.tokens[prev - 1] {
                    NsToken::Punct('+' | '.') => return self.value(prev - 1, false),
                    // A named argument, read as the ones before it are.
                    NsToken::Ident(_)
                        if self.inside[prev].is_some_and(|open| self.is(open, '(')) =>
                    {
                        at = prev - 1;
                    }
                    _ => return Before::Nothing,
                },
                NsToken::Punct(',') => {
                    // The keys of a mapping are not joined to each other.
                    // A substitution puts its replacement into the text it
                    // is called on, never behind its pattern.
                    return match self.inside[prev] {
                        Some(open) if self.is(open, '{') || self.prints(open) => Before::Nothing,
                        Some(open) if self.parts_a_substitution(open, prev) => Before::Handed,
                        _ => self.value(prev, true),
                    };
                }
                NsToken::Punct('(') => match prev_non_nl(&self.tokens, prev) {
                    Some(name) if self.ident(name).is_some() => return self.handed(name),
                    Some(end) if self.is(end, ')') || self.is(end, ']') => return Before::Handed,
                    // Brackets around one value, not around a list.
                    _ if !self.lists(prev) => at = prev,
                    _ => return Before::Nothing,
                },
                _ => return Before::Nothing,
            }
        }
    }

    /// Whether the comma at `comma` is the first one in the arguments of a
    /// known substitution call that opens at `open`: it parts the pattern
    /// from the replacement. The call is a method of that name that the
    /// program does not define itself.
    fn parts_a_substitution(&self, open: usize, comma: usize) -> bool {
        if !self.is(open, '(') {
            return false;
        }
        let Some(name) = prev_non_nl(&self.tokens, open) else {
            return false;
        };
        let known = name > 0
            && self.is(name - 1, '.')
            && self.ident(name).is_some_and(|called| {
                SUBSTITUTES.contains(&called) && !self.defined.contains(called)
            });
        known && !(open + 1..comma).any(|at| self.is(at, ',') && self.inside[at] == Some(open))
    }

    /// Whether the bracket at `open` holds more than one entry.
    fn lists(&self, open: usize) -> bool {
        (open..self.close[open]).any(|at| self.is(at, ',') && self.inside[at] == Some(open))
    }

    /// The value that ends in front of the token at `end`.
    fn value(&self, end: usize, argument: bool) -> Before {
        let Some(at) = prev_non_nl(&self.tokens, end) else {
            return Before::Nothing;
        };
        if self.spelled(at).is_some() {
            return Before::Piece { at, argument };
        }
        match &self.tokens[at] {
            NsToken::Ident(_) | NsToken::Punct(')' | ']' | '}') => Before::Unknown,
            _ => Before::Nothing,
        }
    }

    /// What the function named at `name` may join its only literal to.
    fn handed(&self, name: usize) -> Before {
        if self.prints(name + 1) {
            return Before::Nothing;
        }
        if name > 1 && self.is(name - 1, '.') {
            let owner = name - 2;
            let held = match &self.tokens[owner] {
                NsToken::Ident(value) => self.strings.contains_key(value),
                NsToken::Str { .. } => true,
                _ => false,
            };
            if held {
                return Before::Piece {
                    at: owner,
                    argument: false,
                };
            }
            return Before::Handed;
        }
        if self
            .ident(name)
            .is_some_and(|name| self.defined.contains(name))
        {
            return Before::Handed;
        }
        Before::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::joined_texts;

    /// TSK-1766: what stands in front of a literal decides whether it is
    /// read behind an unknown value, joined to a known piece or on its own.
    #[test]
    fn a_literal_is_read_with_what_it_is_joined_to() {
        for (code, text) in [
            ("f(d, \"/a/b\")", "\u{1}/a/b"),
            ("[d, \"/a/b\"]", "\u{1}/a/b"),
            ("d.f(\"/a/b\")", "\u{1}/a/b"),
            ("g(x).f(\"/a/b\")", "\u{1}/a/b"),
            ("def f(p): g(p)\nf(\"/a/b\")", "\u{1}/a/b"),
            ("d << \"/a\"", "\u{1}/a"),
            ("d += r\"/a\"", "\u{1}/a"),
            ("f(d, x=\"/a\")", "\u{1}/a"),
            ("\"a\".f(\"b\")", "ab"),
            ("f([\"a\", \"b\", \"c\"])", "bc"),
            ("x = \"a\"; f(x + \"b\")", "ab"),
            ("\"{}{}\".format(\"a\", \"b\")", "ab"),
            ("\"%s-%s\" % (\"a\", d)", "a-%s"),
            ("x = \"a\"; f\"{x}b\"", "ab"),
            ("\"\\x61\\142\"", "ab"),
        ] {
            let texts = joined_texts(code);
            assert!(texts.iter().any(|t| t == text), "{code}: {texts:?}");
        }
        for code in [
            "f(\"/a/b\")",
            "f(\"/a/b\", d)",
            "d.f(\"/a\")",
            "print(d, \"/a/b\")",
            "x = \"/a/b\"",
            "{\"x\": d, \"/a/b\": e}",
            "[(\"x\", d), (\"/a/b\", e)]",
            "if x == \"/a/b\": y",
            "f(d)\ng(\"/a/b\")",
        ] {
            let texts = joined_texts(code);
            assert!(
                !texts.iter().any(|t| t.contains('\u{1}')),
                "{code}: {texts:?}"
            );
        }
    }

    /// A substitution method puts its replacement into the text it is called
    /// on: the pattern and the replacement are not joined, and a replacement
    /// that looks like a path is read behind an unknown value.
    #[test]
    fn a_substitution_keeps_its_pattern_and_replacement_apart() {
        for code in [
            "s.replace(\"pol\", \"icy.json\")",
            "s.read().replace(\"pol\", \"icy.json\")",
            "s.replaceAll(\"pol\", \"icy.json\")",
            "re.sub(\"pol\", \"icy.json\", s)",
            "re.subn(\"pol\", \"icy.json\", s)",
            "s.gsub(\"pol\", \"icy.json\")",
            "s.sub(\"pol\", \"icy.json\")",
        ] {
            let texts = joined_texts(code);
            assert!(
                !texts.iter().any(|t| t == "policy.json"),
                "{code}: {texts:?}"
            );
            assert!(texts.iter().any(|t| t == "icy.json"), "{code}: {texts:?}");
        }
        for (code, text) in [
            // The replacement goes into a text the program does not show.
            ("s.replace(\"x\", \"/a/b\")", "\u{1}/a/b"),
            ("re.sub(\"x\", \"/a/b\", s)", "\u{1}/a/b"),
            // A literal receiver is still joined to the pattern.
            ("\"pol\".replace(\"icy.json\", s)", "policy.json"),
            // The argument after the replacement is joined as before.
            ("re.sub(\"x\", \"pol\", \"icy.json\")", "policy.json"),
            // Other calls, a bare function and a method the program defines
            // join their arguments as before.
            ("f(\"pol\", \"icy.json\")", "policy.json"),
            ("s.f(\"pol\", \"icy.json\")", "policy.json"),
            ("replace(\"pol\", \"icy.json\")", "policy.json"),
            ("sub(\"pol\", \"icy.json\")", "policy.json"),
            (
                "def replace(a, b): open(a + b)\nx.replace(\"pol\", \"icy.json\")",
                "policy.json",
            ),
        ] {
            let texts = joined_texts(code);
            assert!(texts.iter().any(|t| t == text), "{code}: {texts:?}");
        }
    }
}
