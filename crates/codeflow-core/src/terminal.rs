//! Shared cf-ui terminal signs, state words, colours, capability detection,
//! and TSK-388-safe styled terminal writers (TSK-1844).
//!
//! `look/terminal.json` (`cf-terminal/1`) and `look/states.json`
//! (`cf-states/1`) are embedded here and pinned byte-for-byte against
//! `ui/look/` by `crates/codeflow-core/tests/terminal_contract.rs`.
//!
//! Safety boundary:
//! - Every untrusted value (branch names, record titles, paths, remote errors)
//!   passes through [`crate::git::display_print`] before reaching any output.
//! - Only fixed contract tokens ([`Token`]), constructed solely inside this
//!   module from the embedded tables, may carry ANSI SGR escape sequences, and
//!   only when [`Style::Colour`] is selected (stream is a terminal and
//!   `NO_COLOR` is unset or empty).
//! - Under [`Style::Plain`] (pipe, file, or non-empty `NO_COLOR`), every sign
//!   renders as its contract `plain` text beside its word with zero `0x1b`
//!   bytes.
//! - Never a sign without its word; any unknown state renders as `? Unknown`.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fmt;
use std::io::IsTerminal;
use std::sync::OnceLock;

use serde::Deserialize;

const TERMINAL_JSON: &str = include_str!("look/terminal.json");
const STATES_JSON: &str = include_str!("look/states.json");

/// Raw embedded `terminal.json` text, for contract parity testing.
#[must_use]
pub fn terminal_json() -> &'static str {
    TERMINAL_JSON
}

/// Raw embedded `states.json` text, for contract parity testing.
#[must_use]
pub fn states_json() -> &'static str {
    STATES_JSON
}

/// One sign entry in `terminal.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignSpec {
    pub sign: String,
    pub plain: String,
    pub word: String,
    pub colour: String,
}

/// Light and dark hex palettes in `terminal.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColourPalettes {
    pub light: BTreeMap<String, String>,
    pub dark: BTreeMap<String, String>,
}

/// Parsed `cf-terminal/1` contract.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalContract {
    pub schema: String,
    pub note: String,
    pub colours: ColourPalettes,
    pub ansi16: BTreeMap<String, u8>,
    pub signs: BTreeMap<String, SignSpec>,
    pub basis: BTreeMap<String, SignSpec>,
    pub order: Vec<String>,
    pub width: usize,
}

/// One state entry in `states.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateSpec {
    pub label: String,
    pub help: String,
    pub mark: String,
    pub counted: bool,
}

/// Fleet mapping tables in `states.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FleetStates {
    pub note: String,
    pub task: BTreeMap<String, String>,
    pub entry: BTreeMap<String, String>,
    pub request: BTreeMap<String, String>,
    pub answer: BTreeMap<String, String>,
    pub capability: BTreeMap<String, String>,
    pub detail: BTreeMap<String, BTreeMap<String, String>>,
}

/// One priority entry in `states.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrioritySpec {
    pub label: String,
    pub rank: i32,
}

/// One source entry in `states.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSpec {
    pub label: String,
    pub help: String,
}

/// Parsed `cf-states/1` contract.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatesContract {
    pub schema: String,
    pub note: String,
    pub order: Vec<String>,
    pub states: BTreeMap<String, StateSpec>,
    pub fleet: FleetStates,
    pub board: BTreeMap<String, String>,
    pub priority: BTreeMap<String, PrioritySpec>,
    pub source: BTreeMap<String, SourceSpec>,
}

/// The parsed embedded `terminal.json` contract.
///
/// # Panics
///
/// When the embedded JSON does not match `cf-terminal/1`, ruled out by tests.
#[must_use]
pub fn terminal_contract() -> &'static TerminalContract {
    static CONTRACT: OnceLock<TerminalContract> = OnceLock::new();
    CONTRACT.get_or_init(|| {
        let parsed: TerminalContract =
            serde_json::from_str(TERMINAL_JSON).expect("embedded terminal.json is valid");
        assert_eq!(parsed.schema, "cf-terminal/1");
        parsed
    })
}

/// The parsed embedded `states.json` contract.
///
/// # Panics
///
/// When the embedded JSON does not match `cf-states/1`, ruled out by tests.
#[must_use]
pub fn states_contract() -> &'static StatesContract {
    static CONTRACT: OnceLock<StatesContract> = OnceLock::new();
    CONTRACT.get_or_init(|| {
        let parsed: StatesContract =
            serde_json::from_str(STATES_JSON).expect("embedded states.json is valid");
        assert_eq!(parsed.schema, "cf-states/1");
        parsed
    })
}

/// Whether output on a given stream uses colour and Unicode signs, or plain
/// ASCII signs with zero escape bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// The stream is a terminal and `NO_COLOR` is unset or empty.
    Colour,
    /// The stream is piped/redirected or `NO_COLOR` is non-empty.
    Plain,
}

/// The one rule that decides whether colour is used for a stream: only when
/// that exact stream is a terminal and `NO_COLOR` is unset or empty.
#[must_use]
pub fn style_for(is_terminal: bool, no_color: Option<&OsStr>) -> Style {
    let no_color_set = no_color.is_some_and(|value| !value.is_empty());
    if is_terminal && !no_color_set {
        Style::Colour
    } else {
        Style::Plain
    }
}

/// Decide the style for a concrete stream, reading `NO_COLOR` from the
/// current environment. Each stream checks its own `IsTerminal`.
#[must_use]
pub fn for_stream<T: IsTerminal>(stream: &T) -> Style {
    style_for(
        stream.is_terminal(),
        std::env::var_os("NO_COLOR").as_deref(),
    )
}

/// Style for standard output.
#[must_use]
pub fn stdout_style() -> Style {
    for_stream(&std::io::stdout())
}

/// Style for standard error.
#[must_use]
pub fn stderr_style() -> Style {
    for_stream(&std::io::stderr())
}

/// Every sign defined in `terminal.json` `signs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sign {
    ToDo,
    InProgress,
    OnHold,
    NeedsReview,
    ReadyToMerge,
    Merged,
    Done,
    Approved,
    Running,
    Planned,
    NeedsYou,
    NeedsAction,
    Waiting,
    Overdue,
    AtRisk,
    Failed,
    Unknown,
    Inactive,
}

impl Sign {
    /// Every sign in contract order.
    pub const ALL: &'static [Self] = &[
        Self::ToDo,
        Self::InProgress,
        Self::OnHold,
        Self::NeedsReview,
        Self::ReadyToMerge,
        Self::Merged,
        Self::Done,
        Self::Approved,
        Self::Running,
        Self::Planned,
        Self::NeedsYou,
        Self::NeedsAction,
        Self::Waiting,
        Self::Overdue,
        Self::AtRisk,
        Self::Failed,
        Self::Unknown,
        Self::Inactive,
    ];

    /// The contract key in `terminal.json` `signs`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::ToDo => "to-do",
            Self::InProgress => "in-progress",
            Self::OnHold => "on-hold",
            Self::NeedsReview => "needs-review",
            Self::ReadyToMerge => "ready-to-merge",
            Self::Merged => "merged",
            Self::Done => "done",
            Self::Approved => "approved",
            Self::Running => "running",
            Self::Planned => "planned",
            Self::NeedsYou => "needs-you",
            Self::NeedsAction => "needs-action",
            Self::Waiting => "waiting",
            Self::Overdue => "overdue",
            Self::AtRisk => "at-risk",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Inactive => "inactive",
        }
    }

    /// Look up a sign by its `terminal.json` key; unknown keys return
    /// [`Sign::Unknown`].
    #[must_use]
    pub fn by_key(key: &str) -> Self {
        match key {
            "to-do" => Self::ToDo,
            "in-progress" => Self::InProgress,
            "on-hold" => Self::OnHold,
            "needs-review" => Self::NeedsReview,
            "ready-to-merge" => Self::ReadyToMerge,
            "merged" => Self::Merged,
            "done" => Self::Done,
            "approved" => Self::Approved,
            "running" => Self::Running,
            "planned" => Self::Planned,
            "needs-you" => Self::NeedsYou,
            "needs-action" => Self::NeedsAction,
            "waiting" => Self::Waiting,
            "overdue" => Self::Overdue,
            "at-risk" => Self::AtRisk,
            "failed" => Self::Failed,
            "inactive" => Self::Inactive,
            _ => Self::Unknown,
        }
    }

    /// The contract specification for this sign.
    ///
    /// # Panics
    ///
    /// Never for valid embedded `terminal.json`, verified by tests.
    #[must_use]
    pub fn spec(self) -> &'static SignSpec {
        terminal_contract()
            .signs
            .get(self.key())
            .expect("every Sign variant exists in embedded terminal.json")
    }

    /// The Unicode sign string.
    #[must_use]
    pub fn sign(self) -> &'static str {
        &self.spec().sign
    }

    /// The plain ASCII fallback string.
    #[must_use]
    pub fn plain(self) -> &'static str {
        &self.spec().plain
    }

    /// The default human word from `terminal.json`.
    #[must_use]
    pub fn word(self) -> &'static str {
        &self.spec().word
    }

    /// The semantic colour role name from `terminal.json`.
    #[must_use]
    pub fn colour(self) -> &'static str {
        &self.spec().colour
    }

    /// The `ansi16` SGR code for this sign's colour, or `None` for `"text"`.
    #[must_use]
    pub fn ansi16(self) -> Option<u8> {
        terminal_contract().ansi16.get(self.colour()).copied()
    }

    /// Build a contract token with this sign and its default word.
    #[must_use]
    pub fn token(self, style: Style) -> Token {
        Token::from_spec(self.spec(), self.word(), style)
    }

    /// Build a contract token with this sign and its default word, omitting
    /// ANSI colour when `count == 0` so zero counts never read as a fault.
    #[must_use]
    pub fn token_for_count(self, count: usize, style: Style) -> Token {
        Token::from_spec_coloured(self.spec(), self.word(), style, count != 0)
    }

    /// Build a contract token with this sign and a fixed static word.
    #[must_use]
    pub fn with_word(self, word: &'static str, style: Style) -> Token {
        Token::from_spec(self.spec(), word, style)
    }

    /// Build a contract token with this sign and a fixed static word, omitting
    /// ANSI colour when `count == 0` so zero counts never read as a fault.
    #[must_use]
    pub fn with_word_for_count(self, word: &'static str, count: usize, style: Style) -> Token {
        Token::from_spec_coloured(self.spec(), word, style, count != 0)
    }
}

/// Every basis mark defined in `terminal.json` `basis`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Basis {
    Verified,
    Reported,
    Unknown,
}

impl Basis {
    /// Every basis mark in contract order.
    pub const ALL: &'static [Self] = &[Self::Verified, Self::Reported, Self::Unknown];

    /// The contract key in `terminal.json` `basis`.
    #[must_use]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Verified => "verified",
            Self::Reported => "reported",
            Self::Unknown => "unknown",
        }
    }

    /// The contract specification for this basis mark.
    ///
    /// # Panics
    ///
    /// Never for valid embedded `terminal.json`, verified by tests.
    #[must_use]
    pub fn spec(self) -> &'static SignSpec {
        terminal_contract()
            .basis
            .get(self.key())
            .expect("every Basis variant exists in embedded terminal.json")
    }

    /// Build a contract token for this basis mark.
    #[must_use]
    pub fn token(self, style: Style) -> Token {
        let spec = self.spec();
        Token::from_spec(spec, &spec.word, style)
    }
}

/// A rendered contract sign beside its word.
///
/// A `Token` can only be constructed inside this module from embedded
/// `terminal.json` / `states.json` tables and `&'static str` labels, so no
/// untrusted value can inject ANSI escape codes through it. It deliberately
/// does not implement [`fmt::Display`], preventing accidental passage to
/// shadowed `println!` macros that escape `\x1b`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    rendered: String,
    visible_chars: usize,
}

impl Token {
    fn from_spec(spec: &SignSpec, word: &'static str, style: Style) -> Self {
        Self::from_spec_coloured(spec, word, style, true)
    }

    fn from_spec_coloured(
        spec: &SignSpec,
        word: &'static str,
        style: Style,
        coloured: bool,
    ) -> Self {
        let (rendered, visible_chars) = match style {
            Style::Colour => {
                let visible = spec.sign.chars().count() + 1 + word.chars().count();
                let rendered = if coloured {
                    match terminal_contract().ansi16.get(&spec.colour).copied() {
                        Some(code) => format!("\x1b[{code}m{}\x1b[0m {word}", spec.sign),
                        None => format!("{} {word}", spec.sign),
                    }
                } else {
                    format!("{} {word}", spec.sign)
                };
                (rendered, visible)
            }
            Style::Plain => {
                if spec.plain.eq_ignore_ascii_case(word) {
                    (word.to_string(), word.chars().count())
                } else {
                    let visible = spec.plain.chars().count() + 1 + word.chars().count();
                    (format!("{} {word}", spec.plain), visible)
                }
            }
        };
        Self {
            rendered,
            visible_chars,
        }
    }

    /// The rendered bytes as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.rendered
    }

    /// The visible character width (excluding ANSI SGR escape sequences),
    /// for column alignment.
    #[must_use]
    pub fn visible_chars(&self) -> usize {
        self.visible_chars
    }
}

/// Look up a `states.json` state key and render its mark and label. Unknown
/// keys render as `? Unknown`.
#[must_use]
pub fn contract_state_token(state_key: &str, style: Style) -> Token {
    if let Some(spec) = states_contract().states.get(state_key) {
        let sign = Sign::by_key(&spec.mark);
        Token::from_spec(sign.spec(), &spec.label, style)
    } else {
        Sign::Unknown.token(style)
    }
}

/// Look up a capability status (`planned`, `building`, `shipped`,
/// `deprecated`), keeping the capability word beside its fitting cf-ui sign.
/// Unknown values render as `? Unknown`.
#[must_use]
pub fn capability_token(status: &str, style: Style) -> Token {
    capability_token_for_count(status, 1, style)
}

/// Count-aware variant of [`capability_token`]: omits colour when `count == 0`.
#[must_use]
pub fn capability_token_for_count(status: &str, count: usize, style: Style) -> Token {
    match status {
        "shipped" => Sign::Done.with_word_for_count("shipped", count, style),
        "building" => Sign::InProgress.with_word_for_count("building", count, style),
        "planned" => Sign::Planned.with_word_for_count("planned", count, style),
        "deprecated" => Sign::Inactive.with_word_for_count("deprecated", count, style),
        _ => Sign::Unknown.token_for_count(count, style),
    }
}

/// Look up a state key (from [`crate::state_words`] or `states.json`) and
/// render its sign beside its word. Unknown keys render as `? Unknown`.
#[must_use]
pub fn state_token(key: &str, style: Style) -> Token {
    state_token_for_count(key, 1, style)
}

/// Count-aware variant of [`state_token`]: omits colour when `count == 0`.
#[must_use]
pub fn state_token_for_count(key: &str, count: usize, style: Style) -> Token {
    let (sign, word) = crate::state_words::sign_and_label(key);
    sign.with_word_for_count(word, count, style)
}

/// Look up a record frontmatter `status` (`todo`, `planning`, `in_progress`,
/// `blocked`, `complete`, `cancelled`, `received`, `placed`, `closed`,
/// `declined`, `superseded`, `open`, `dropped`, ...) and render its sign
/// beside its word. Unknown values render as `? Unknown`.
#[must_use]
pub fn record_token(status: &str, style: Style) -> Token {
    record_token_for_count(status, 1, style)
}

/// Count-aware variant of [`record_token`]: omits colour when `count == 0`.
#[must_use]
pub fn record_token_for_count(status: &str, count: usize, style: Style) -> Token {
    let (sign, word) = crate::state_words::record_sign_and_label(status);
    sign.with_word_for_count(word, count, style)
}

/// One terminal line assembled safely under TSK-388: every untrusted text
/// fragment passes through [`crate::git::display_print`], while fixed
/// contract tokens ([`Token`]) may carry their `ansi16` colour sequence when
/// `Style::Colour` is active.
///
/// Deliberately does not implement [`fmt::Display`], so it cannot be passed
/// to shadowed `println!` by mistake.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Line(String);

impl Line {
    /// An empty line.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a contract token (sign beside its word).
    pub fn token(&mut self, token: &Token) -> &mut Self {
        self.0.push_str(token.as_str());
        self
    }

    /// Append a contract token left-aligned to `width` visible characters
    /// (ignoring ANSI escape bytes).
    pub fn token_padded(&mut self, token: &Token, width: usize) -> &mut Self {
        self.0.push_str(token.as_str());
        let pad = width.saturating_sub(token.visible_chars());
        for _ in 0..pad {
            self.0.push(' ');
        }
        self
    }

    /// Append text escaped under the TSK-388 sink rule
    /// ([`crate::git::display_print`]).
    pub fn text(&mut self, text: &str) -> &mut Self {
        self.0.push_str(&crate::git::display_print(text));
        self
    }

    /// Append another already-safe line inline.
    pub fn append(&mut self, other: &Line) -> &mut Self {
        self.0.push_str(&other.0);
        self
    }

    /// Support `write!(line, ...)` under the TSK-388 sink rule.
    ///
    /// # Errors
    /// Never; matches [`fmt::Write`].
    pub fn write_fmt(&mut self, args: fmt::Arguments<'_>) -> fmt::Result {
        self.text(&args.to_string());
        Ok(())
    }

    /// The assembled line bytes.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The assembled line as an owned string.
    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }

    /// Whether the line is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Multi-line terminal output assembled safely under TSK-388: plain lines
/// pass through [`crate::git::display_print`] and styled lines come from
/// [`Line`] / [`Token`].
///
/// Deliberately does not implement [`fmt::Display`], matching
/// [`crate::git::TextBlock`].
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct StyledBlock(String);

impl StyledBlock {
    /// An empty block.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Append a completed [`Line`] followed by a newline.
    pub fn push_line(&mut self, line: &Line) {
        self.0.push_str(line.as_str());
        self.0.push('\n');
    }

    /// Build and append one [`Line`] followed by a newline.
    pub fn line(&mut self, build: impl FnOnce(&mut Line)) {
        let mut line = Line::new();
        build(&mut line);
        self.push_line(&line);
    }

    /// Append an already-safe [`StyledBlock`] preserving its tokens.
    pub fn push_styled(&mut self, other: &StyledBlock) {
        self.0.push_str(&other.0);
    }

    /// Append an already-safe [`crate::git::TextBlock`] without re-indenting
    /// its column-0 lines.
    pub fn push_block(&mut self, block: &crate::git::TextBlock) {
        self.0.push_str(block.as_str());
    }

    /// Convert a plain (`Style::Plain`) styled block into a
    /// [`crate::git::TextBlock`], preserving every line at column 0 without
    /// re-indenting.
    #[must_use]
    pub fn to_text_block(&self) -> crate::git::TextBlock {
        let mut block = crate::git::TextBlock::new();
        for line in self.0.split_inclusive('\n') {
            block.push_str(line);
        }
        block
    }

    /// Append one call's plain text under [`crate::git::display_print`].
    pub fn push_str(&mut self, text: &str) {
        self.0.push_str(&crate::git::display_print(text));
    }

    /// Support `write!` / `writeln!` for plain lines under the TSK-388 rule.
    ///
    /// # Errors
    /// Never; matches [`fmt::Write`].
    pub fn write_fmt(&mut self, args: fmt::Arguments<'_>) -> fmt::Result {
        self.push_str(&args.to_string());
        Ok(())
    }

    /// The block's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The block's text, owned.
    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }

    /// Whether the block is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::ops::Deref for StyledBlock {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_for_requires_terminal_and_unset_or_empty_no_color() {
        assert_eq!(style_for(true, None), Style::Colour);
        assert_eq!(style_for(true, Some(OsStr::new(""))), Style::Colour);
        assert_eq!(style_for(true, Some(OsStr::new("1"))), Style::Plain);
        assert_eq!(style_for(true, Some(OsStr::new("0"))), Style::Plain);
        assert_eq!(style_for(false, None), Style::Plain);
        assert_eq!(style_for(false, Some(OsStr::new(""))), Style::Plain);
        assert_eq!(style_for(false, Some(OsStr::new("1"))), Style::Plain);
    }

    #[test]
    fn plain_tokens_never_emit_escape_bytes_and_deduplicate_matching_words() {
        for sign in Sign::ALL {
            let tok = sign.token(Style::Plain);
            assert!(
                !tok.as_str().contains('\x1b'),
                "{}: {:?}",
                sign.key(),
                tok.as_str()
            );
            let expected = if sign.plain().eq_ignore_ascii_case(sign.word()) {
                sign.word().to_string()
            } else {
                format!("{} {}", sign.plain(), sign.word())
            };
            assert_eq!(tok.as_str(), expected);
            assert_eq!(tok.visible_chars(), expected.chars().count());
        }
        assert_eq!(Sign::Done.token(Style::Plain).as_str(), "Done");
        assert_eq!(Sign::Done.with_word("done", Style::Plain).as_str(), "done");
        assert_eq!(
            Sign::Approved.with_word("Passed", Style::Plain).as_str(),
            "ok Passed"
        );
        assert_eq!(Sign::Failed.token(Style::Plain).as_str(), "x Failed");
        for basis in Basis::ALL {
            let tok = basis.token(Style::Plain);
            assert!(!tok.as_str().contains('\x1b'));
            let spec = basis.spec();
            assert_eq!(tok.as_str(), format!("{} {}", spec.plain, spec.word));
        }
    }

    #[test]
    fn zero_count_tokens_omit_colour_even_in_colour_mode() {
        let zero_err = state_token_for_count("invalid", 0, Style::Colour);
        assert_eq!(zero_err.as_str(), "✕ Record error");
        assert!(!zero_err.as_str().contains('\x1b'));

        let nonzero_err = state_token_for_count("invalid", 2, Style::Colour);
        assert_eq!(nonzero_err.as_str(), "\x1b[31m✕\x1b[0m Record error");

        let zero_done = record_token_for_count("complete", 0, Style::Colour);
        assert_eq!(zero_done.as_str(), "■ Done");
        assert!(!zero_done.as_str().contains('\x1b'));

        let nonzero_done = record_token_for_count("complete", 2, Style::Colour);
        assert_eq!(nonzero_done.as_str(), "\x1b[32m■\x1b[0m Done");

        let zero_cap = capability_token_for_count("shipped", 0, Style::Colour);
        assert_eq!(zero_cap.as_str(), "■ shipped");
        assert!(!zero_cap.as_str().contains('\x1b'));

        let nonzero_cap = capability_token_for_count("shipped", 3, Style::Colour);
        assert_eq!(nonzero_cap.as_str(), "\x1b[32m■\x1b[0m shipped");
    }

    #[test]
    fn colour_tokens_colour_only_the_sign_and_keep_the_word() {
        let merged = Sign::Merged.token(Style::Colour);
        assert_eq!(merged.as_str(), "\x1b[32m◆\x1b[0m Merged");
        let failed = Sign::Failed.token(Style::Colour);
        assert_eq!(failed.as_str(), "\x1b[31m✕\x1b[0m Failed");
        let todo = Sign::ToDo.token(Style::Colour);
        assert_eq!(todo.as_str(), "□ To do");
        let unknown = state_token("nonexistent-state", Style::Colour);
        assert_eq!(unknown.as_str(), "\x1b[2m?\x1b[0m Unknown");
        let unknown_plain = state_token("nonexistent-state", Style::Plain);
        assert_eq!(unknown_plain.as_str(), "? Unknown");
    }

    #[test]
    fn line_escapes_untrusted_ansi_and_indents_forged_newlines() {
        let mut line = Line::new();
        line.token(&Sign::Merged.token(Style::Colour));
        line.text(": TSK-001 \x1b[31mFAKE\nforged: line");
        assert_eq!(
            line.as_str(),
            "\x1b[32m◆\x1b[0m Merged: TSK-001 \\x1b[31mFAKE\n  forged: line"
        );

        let mut plain = Line::new();
        plain.token(&Sign::Merged.token(Style::Plain));
        plain.text(": TSK-001 \x1b[31mFAKE\nforged: line");
        assert!(!plain.as_str().contains('\x1b'));
        assert_eq!(
            plain.as_str(),
            "+ Merged: TSK-001 \\x1b[31mFAKE\n  forged: line"
        );
    }
}
