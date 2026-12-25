//! The changelog standard's check of new notes (TSK-1773).
//!
//! `docs/changelog-standard.md` says how a changelog is written, and
//! `docs/plan/changelog-starting-point-2026-12-23.md` says what this check
//! refuses and what it only warns about. The check compares the text a
//! change starts from with the text it ends with. Only what is new is
//! judged: a version the change adds or alters, and an entry whose text the
//! old changelog did not hold.
//!
//! This module reads no file and no repository: [`check`] judges the texts
//! it is given, for one set of [`ChangelogPaths`]. A repository whose parts
//! have versions of their own would call it once for each part.

use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::LazyLock;

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, LinkType, Options, Parser, Tag, TagEnd};
use regex::Regex;

use crate::scaffold::version;

mod wording;

/// The groups of a version, in the order the standard gives them.
pub const GROUPS: [&str; 6] = [
    "Added",
    "Changed",
    "Deprecated",
    "Removed",
    "Fixed",
    "Security",
];

/// Where one changelog lives, as paths from the repository root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChangelogPaths {
    /// The changelog itself.
    pub changelog: &'static str,
    /// The old changelog, kept word for word.
    pub archive: &'static str,
    /// The folder of notes a release tool joins into the next version.
    pub notes: &'static str,
}

/// The one changelog of a repository.
pub const REPOSITORY: ChangelogPaths = ChangelogPaths {
    changelog: "CHANGELOG.md",
    archive: "CHANGELOG-ARCHIVE.md",
    notes: "changelog.d",
};

/// The texts on one side of a change; `None` for a file that is not there.
#[derive(Debug, Clone, Copy, Default)]
pub struct Texts<'a> {
    pub changelog: Option<&'a str>,
    pub archive: Option<&'a str>,
    /// The path of each file that is there and whose text could not be
    /// read, with the reason, such as `is larger than 8 MiB`.
    pub unread: &'a [(&'a str, &'a str)],
}

impl Texts<'_> {
    fn unread(&self, path: &str) -> Option<&str> {
        let file = self.unread.iter().find(|(file, _)| *file == path);
        file.map(|(_, why)| *why)
    }
}

/// A file in the notes folder that a change adds or edits.
#[derive(Debug, Clone, Copy)]
pub struct Note<'a> {
    pub path: &'a str,
    /// The text before the change, `None` for a new file.
    pub before: Option<&'a str>,
    pub after: &'a str,
}

/// How much a fault weighs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Weight {
    /// The file itself shows the fault: reported at the policy's level.
    Refused,
    /// A person decides: never more than a warning.
    Advice,
}

/// One mistake, where it stands and the correct form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub path: String,
    /// The line, counted from 1; `None` when the file is gone.
    pub line: Option<usize>,
    pub weight: Weight,
    /// What is wrong.
    pub what: String,
    /// The correct form, as an instruction.
    pub form: String,
}

/// What [`check`] found.
#[derive(Debug, Default)]
pub struct Outcome {
    pub faults: Vec<Fault>,
    /// The change adds or edits at least one entry.
    pub new_entry: bool,
    /// At least one of those entries is a breaking one.
    pub new_breaking: bool,
}

/// Judge what a change adds to one changelog.
#[must_use]
pub fn check(
    paths: &ChangelogPaths,
    before: &Texts<'_>,
    after: &Texts<'_>,
    notes: &[Note<'_>],
) -> Outcome {
    let mut run = Run {
        path: paths.changelog.to_string(),
        out: Outcome::default(),
    };
    let old = Document::read(before.changelog.unwrap_or_default());
    let blank = |text: &str| text.bytes().all(|byte| byte.is_ascii_whitespace());
    let held =
        before.changelog.is_some_and(|was| !blank(was)) || before.unread(paths.changelog).is_some();
    let keep = "keep the file; an empty one holds the title and `## [Unreleased]`";
    match after.changelog {
        Some(now) if held && blank(now) => {
            run.advise(1, "the changelog is empty".into(), keep.into());
        }
        Some(now) if before.changelog != Some(now) => {
            let new = Document::read(now);
            let archive = after.archive.map(Document::read);
            run.structure(&new, &old);
            let unread = after.unread(paths.archive);
            run.versions(paths, &new, &old, archive.as_ref(), unread);
        }
        None if held && after.unread(paths.changelog).is_none() => {
            let what = "the changelog is gone".into();
            run.add(None, Weight::Advice, what, keep.into());
        }
        _ => {}
    }
    run.path = paths.archive.to_string();
    run.archive(paths, before, after, &old);
    for note in notes {
        run.path = note.path.to_string();
        run.note(note);
    }
    run.out
}

/// The faults of one file under judgment.
struct Run {
    path: String,
    out: Outcome,
}

impl Run {
    fn add(&mut self, line: Option<usize>, weight: Weight, what: String, form: String) {
        self.out.faults.push(Fault {
            path: self.path.clone(),
            line,
            weight,
            what,
            form,
        });
    }

    fn refuse(&mut self, line: usize, what: String, form: String) {
        self.add(Some(line), Weight::Refused, what, form);
    }

    fn advise(&mut self, line: usize, what: String, form: String) {
        self.add(Some(line), Weight::Advice, what, form);
    }

    /// Doubles, order and text that hides what follows it, over a whole
    /// file. A fault `old` already has is only a warning: the change did not
    /// make it, and an archive cannot be edited to repair it. Each old fault
    /// excuses one new one.
    fn structure(&mut self, new: &Document<'_>, old: &Document<'_>) {
        let mut known: Vec<String> = old.structure().into_iter().map(|f| f.key).collect();
        for fault in new.structure() {
            let weight = match known.iter().position(|key| *key == fault.key) {
                Some(at) => {
                    known.swap_remove(at);
                    Weight::Advice
                }
                None => Weight::Refused,
            };
            self.add(Some(fault.line), weight, fault.what, fault.form);
        }
    }

    fn versions(
        &mut self,
        paths: &ChangelogPaths,
        new: &Document<'_>,
        old: &Document<'_>,
        archive: Option<&Document<'_>>,
        unread: Option<&str>,
    ) {
        let same: BTreeSet<Signature> = old.sections.iter().map(|s| old.signature(s)).collect();
        let entries: BTreeSet<String> = old
            .sections
            .iter()
            .flat_map(|section| &section.blocks)
            .flat_map(Block::entries)
            .map(Entry::key)
            .collect();
        for (at, section) in new.sections.iter().enumerate() {
            if same.contains(&new.signature(section)) {
                continue;
            }
            match &section.heading {
                Heading::Other => {
                    if !old.sections.iter().any(|s| s.raw == section.raw) {
                        self.advise(
                            section.line,
                            format!("`{}` is no heading the check knows, so the text below it is not judged", section.raw),
                            "write a version as `## [1.2.3] - 2026-12-23`".into(),
                        );
                    }
                    continue;
                }
                Heading::Version { name, date } => {
                    self.date(paths, section.line, name, date, archive, unread);
                    let earlier = new.sections[at + 1..].iter().find_map(Section::version);
                    self.link(new, section.line, name, earlier);
                    self.summary(section, name);
                }
                Heading::Unreleased => {}
            }
            self.groups(&section.blocks, &entries, true);
        }
    }

    fn date(
        &mut self,
        paths: &ChangelogPaths,
        line: usize,
        name: &str,
        date: &Date,
        archive: Option<&Document<'_>>,
        unread: Option<&str>,
    ) {
        let form = format!(
            "write `## [{name}] - YYYY-MM-DD` with the day the release was prepared, such as \
             `## [{name}] - 2026-12-23`"
        );
        match date {
            Date::Day => {}
            Date::Missing => self.refuse(line, format!("version {name} has no date"), form),
            Date::Wrong(text) => self.refuse(
                line,
                format!("version {name} has `{text}` where its date belongs"),
                form,
            ),
            Date::Unknown => {
                if let Some(why) = unread {
                    self.advise(
                        line,
                        format!(
                            "version {name} says `date unknown`, and {} {why}, so its original \
                             cannot be compared",
                            paths.archive
                        ),
                        format!("have a person look for the original in {}", paths.archive),
                    );
                } else if !archive.is_some_and(|archive| archive.holds(name)) {
                    self.refuse(
                        line,
                        format!(
                            "version {name} says `date unknown`, and {} does not hold its original",
                            paths.archive
                        ),
                        form,
                    );
                }
            }
        }
    }

    fn link(&mut self, new: &Document<'_>, line: usize, name: &str, earlier: Option<&str>) {
        let address = earlier.map_or_else(
            || format!("https://<host>/<owner>/<project>/releases/tag/v{name}"),
            |earlier| format!("https://<host>/<owner>/<project>/compare/v{earlier}...v{name}"),
        );
        let form = format!("add the line `[{name}]: {address}` after an empty line");
        match new.link(name) {
            None => self.refuse(line, format!("version {name} has no link"), form),
            Some((at, target)) if !real_address(&target) => self.refuse(
                at,
                format!(
                    "the link of version {name} leads to `{target}`, which is no `https` address"
                ),
                format!("write `[{name}]: {address}`"),
            ),
            Some(_) => {}
        }
    }

    fn summary(&mut self, section: &Section<'_>, name: &str) {
        let mut lines = 0;
        let mut first = None;
        for block in &section.blocks {
            match block {
                Block::Heading { .. } => break,
                Block::Text(text) => {
                    first.get_or_insert(text.line);
                    lines += text.lines;
                    self.wording("the summary", text);
                }
                Block::List(_) | Block::Code => {}
            }
        }
        let form = "write 2 to 5 lines below the heading that say what a user notices".to_string();
        match first {
            None => self.refuse(section.line, format!("version {name} has no summary"), form),
            Some(line) if !(2..=5).contains(&lines) => self.advise(
                line,
                format!("the summary of version {name} has {lines} line(s)"),
                form,
            ),
            Some(_) => {}
        }
    }

    /// The groups of a version or a note and the entries in them. `ordered`
    /// is for a version; a release tool puts the groups of a note in order.
    /// Only an entry with text fills a group.
    fn groups(&mut self, blocks: &[Block<'_>], known: &BTreeSet<String>, ordered: bool) {
        let mut seen: Vec<usize> = Vec::new();
        let mut open: Option<(usize, &str)> = None;
        let mut filled = false;
        let mut plain_entry = false;
        for block in blocks {
            match block {
                Block::Heading { line, name } => {
                    self.empty_group(open, filled);
                    open = Some((*line, name));
                    filled = false;
                    plain_entry = false;
                    self.group(*line, name, &mut seen, ordered);
                }
                Block::Text(text) if open.is_some() => {
                    self.advise(
                        text.line,
                        "this text is no entry".into(),
                        "start it with `- `, or move it into the summary".into(),
                    );
                }
                // The summary, or what `note` already named.
                Block::Text(_) | Block::Code => {}
                Block::List(entries) => {
                    if open.is_none() && ordered {
                        self.advise(
                            entries.first().map_or(1, |entry| entry.text.line),
                            "this entry stands in no group".into(),
                            format!("put it under one of {}", group_names()),
                        );
                    }
                    for entry in entries.iter().filter(|entry| entry.text.has_text()) {
                        filled = true;
                        let breaking = entry.breaking();
                        if !known.contains(&entry.key()) {
                            self.out.new_entry = true;
                            self.out.new_breaking |= breaking.is_some();
                            self.entry(entry, breaking, plain_entry);
                        }
                        plain_entry |= breaking.is_none();
                    }
                }
            }
        }
        self.empty_group(open, filled);
    }

    fn empty_group(&mut self, open: Option<(usize, &str)>, filled: bool) {
        if let (Some((line, name)), false) = (open, filled) {
            self.refuse(
                line,
                format!("the group `### {name}` has no entry"),
                "remove the heading, or add an entry that starts with `- `".into(),
            );
        }
    }

    fn group(&mut self, line: usize, name: &str, seen: &mut Vec<usize>, ordered: bool) {
        let Some(place) = GROUPS.iter().position(|group| *group == name) else {
            let form = GROUPS
                .iter()
                .find(|group| group.eq_ignore_ascii_case(name))
                .map_or_else(
                    || format!("use one of {}", group_names()),
                    |group| format!("write `### {group}`"),
                );
            self.refuse(line, format!("`### {name}` is no group"), form);
            return;
        };
        if seen.contains(&place) {
            self.refuse(
                line,
                format!("the group `### {name}` stands here a second time"),
                format!("move its entries under the first `### {name}`"),
            );
        } else if let Some(later) = seen.iter().filter(|other| **other > place).min() {
            if ordered {
                self.refuse(
                    line,
                    format!(
                        "the group `### {name}` stands after `### {}`",
                        GROUPS[*later]
                    ),
                    format!(
                        "move it before `### {}`; the order is {}",
                        GROUPS[*later],
                        GROUPS.join(", ")
                    ),
                );
            }
        }
        seen.push(place);
    }

    fn entry(&mut self, entry: &Entry<'_>, breaking: Option<Breaking>, after_plain: bool) {
        let line = entry.text.line;
        let sentences = entry.text.sentences();
        if sentences > 2 {
            self.advise(
                line,
                format!("the entry has {sentences} sentences"),
                "say it in one or two sentences, and link to a page for more".into(),
            );
        }
        if let Some(breaking) = breaking {
            let form = "write `- **Breaking: <what stops working>.** <What to do about it.>`";
            if breaking == Breaking::OtherForm {
                self.advise(
                    line,
                    "the entry marks a breaking change in another form".into(),
                    form.into(),
                );
            }
            if sentences < 2 {
                self.advise(
                    line,
                    "the breaking entry does not say what to do in a second sentence".into(),
                    form.into(),
                );
            }
            if after_plain {
                self.advise(
                    line,
                    "the breaking entry stands after an entry that breaks nothing".into(),
                    "move it to the top of its group".into(),
                );
            }
        }
        self.wording("the entry", &entry.text);
    }

    fn wording(&mut self, subject: &str, text: &wording::Prose) {
        for slip in text.slips() {
            self.advise(
                slip.line,
                format!("{subject} has {}", slip.what),
                slip.form.into(),
            );
        }
    }

    fn archive(
        &mut self,
        paths: &ChangelogPaths,
        before: &Texts<'_>,
        after: &Texts<'_>,
        old: &Document<'_>,
    ) {
        let restore = format!("restore {} as it was; it never changes", paths.archive);
        let there =
            |side: &Texts<'_>| side.archive.is_some() || side.unread(paths.archive).is_some();
        if there(before) && !there(after) {
            self.add(None, Weight::Refused, "the archive is gone".into(), restore);
            return;
        }
        match (before.archive, after.archive) {
            (Some(was), Some(now)) if was != now => self.refuse(
                first_difference(was, now),
                "the archive differs from here on".into(),
                restore,
            ),
            // The old one could not be read and this one can, so they differ.
            (None, Some(_)) if there(before) => {
                self.refuse(1, "the archive was replaced".into(), restore);
            }
            (None, Some(now)) => {
                self.structure(&Document::read(now), old);
                if let Some(was) = before.changelog.filter(|was| *was != now) {
                    self.advise(
                        first_difference(was, now),
                        format!(
                            "the new archive differs from the old {} from here on",
                            paths.changelog
                        ),
                        format!(
                            "rename the old {} to {} without an edit",
                            paths.changelog, paths.archive
                        ),
                    );
                }
            }
            _ => {}
        }
    }

    /// A file in the notes folder. The entries may still change before they
    /// reach the changelog, so everything here is advice.
    fn note(&mut self, note: &Note<'_>) {
        let first = self.out.faults.len();
        let new = Document::read(note.after);
        let old = Document::read(note.before.unwrap_or_default());
        let known: BTreeSet<String> = old
            .all_blocks()
            .flat_map(Block::entries)
            .map(Entry::key)
            .collect();
        for fault in new.structure() {
            self.advise(fault.line, fault.what, fault.form);
        }
        if let Some(section) = new.sections.first() {
            self.advise(
                section.line,
                format!(
                    "`{}` is a version heading, and a note has only groups",
                    section.raw
                ),
                format!("use one of {}", group_names()),
            );
        }
        let loose = new
            .intro
            .iter()
            .take_while(|b| !matches!(b, Block::Heading { .. }));
        for line in loose.filter_map(Block::line).take(1) {
            self.advise(
                line,
                "this text stands in no group".into(),
                format!("put it under one of {}", group_names()),
            );
        }
        self.groups(&new.intro, &known, false);
        for section in &new.sections {
            self.groups(&section.blocks, &known, false);
        }
        for fault in &mut self.out.faults[first..] {
            fault.weight = Weight::Advice;
        }
    }
}

fn group_names() -> String {
    GROUPS.map(|group| format!("`### {group}`")).join(", ")
}

/// The first line, counted from 1, where two texts differ.
fn first_difference(was: &str, now: &str) -> usize {
    let same = was
        .split_inclusive('\n')
        .zip(now.split_inclusive('\n'))
        .take_while(|(a, b)| a == b)
        .count();
    // Past the end of the shorter text, the last line there is.
    (same + 1).min(now.lines().count().max(1))
}

/// An `https` address with a host, not one of the template's `<words>`.
fn real_address(target: &str) -> bool {
    target.strip_prefix("https://").is_some_and(|rest| {
        rest.starts_with(|c: char| c.is_ascii_alphanumeric()) && !rest.contains(['<', '>'])
    })
}

/// What the heading of a section says.
#[derive(Debug, PartialEq, Eq)]
enum Heading {
    Version {
        name: String,
        date: Date,
    },
    Unreleased,
    /// Another form, such as one a release tool writes.
    Other,
}

#[derive(Debug, PartialEq, Eq)]
enum Date {
    Day,
    /// `date unknown`.
    Unknown,
    Missing,
    /// Something else stands there.
    Wrong(String),
}

impl Heading {
    /// Read a heading line such as `## [1.2.3] - 2026-12-23 [YANKED]`.
    fn read(raw: &str) -> Self {
        let text = raw.trim_start_matches('#').trim();
        if text == "[Unreleased]" {
            return Self::Unreleased;
        }
        let Some((name, rest)) = text.strip_prefix('[').and_then(|text| text.split_once(']'))
        else {
            return Self::Other;
        };
        let apart = rest.is_empty() || rest.starts_with([' ', '\t']);
        if !apart || !version::is_parseable(name) {
            return Self::Other;
        }
        let rest = rest.trim();
        let rest = rest.strip_suffix("[YANKED]").map_or(rest, str::trim_end);
        let date = match rest.strip_prefix("- ").map(str::trim) {
            _ if rest.is_empty() => Date::Missing,
            Some("date unknown") => Date::Unknown,
            Some(day) if is_day(day) => Date::Day,
            Some(other) => Date::Wrong(other.to_string()),
            None => Date::Wrong(rest.to_string()),
        };
        Self::Version {
            name: name.to_string(),
            date,
        }
    }
}

/// `YYYY-MM-DD`, for a day the calendar has.
fn is_day(text: &str) -> bool {
    let bytes = text.as_bytes();
    let shaped = bytes.len() == 10
        && bytes.iter().enumerate().all(|(at, byte)| match at {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return false;
    }
    let number = |range: Range<usize>| text[range].parse::<u32>().unwrap_or(0);
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    (1..=days).contains(&day)
}

/// A version's heading and the text up to the next one.
#[derive(Debug)]
struct Section<'a> {
    line: usize,
    raw: &'a str,
    heading: Heading,
    /// The section in the file, heading included.
    span: Range<usize>,
    blocks: Vec<Block<'a>>,
}

impl Section<'_> {
    fn version(&self) -> Option<&str> {
        match &self.heading {
            Heading::Version { name, .. } => Some(name),
            _ => None,
        }
    }
}

/// A top-level piece of a section. Comments and link lines are left out:
/// readers do not see them.
#[derive(Debug)]
enum Block<'a> {
    /// A `###` heading.
    Heading {
        line: usize,
        name: &'a str,
    },
    Text(wording::Prose),
    List(Vec<Entry<'a>>),
    Code,
}

impl<'a> Block<'a> {
    fn entries(&self) -> &[Entry<'a>] {
        match self {
            Self::List(entries) => entries,
            _ => &[],
        }
    }

    fn line(&self) -> Option<usize> {
        match self {
            Self::Heading { line, .. } => Some(*line),
            Self::Text(text) => Some(text.line),
            Self::List(entries) => entries.first().map(|entry| entry.text.line),
            Self::Code => None,
        }
    }
}

/// One entry of a list, with the entries nested in it.
#[derive(Debug)]
struct Entry<'a> {
    source: &'a str,
    text: wording::Prose,
}

/// How an entry says that it breaks something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Breaking {
    Marked,
    OtherForm,
}

impl Entry<'_> {
    /// The entry's words, whatever its line breaks: what makes it old.
    fn key(&self) -> String {
        self.body().split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn body(&self) -> &str {
        self.source.trim_start_matches(['-', '*', '+']).trim()
    }

    fn breaking(&self) -> Option<Breaking> {
        static OTHER: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)^[*_]*breaking(?: change)?[*_]*\s*:").expect("static pattern")
        });
        // The marker of the list is one character; the rest is the entry's.
        let body = self.source.get(1..).unwrap_or_default().trim_start();
        if body.starts_with("**Breaking:") {
            Some(Breaking::Marked)
        } else {
            OTHER.is_match(body).then_some(Breaking::OtherForm)
        }
    }
}

/// A fault of the whole file, with a key that finds the same fault on the
/// other side of the change.
struct StructureFault {
    key: String,
    line: usize,
    what: String,
    form: String,
}

/// What decides whether a version is new: its text without the link lines
/// of versions, and where its own link leads.
type Signature = (String, Option<String>);

/// A changelog, an archive or a note, read as Markdown.
struct Document<'a> {
    text: &'a str,
    starts: Vec<usize>,
    /// The blocks above the first version.
    intro: Vec<Block<'a>>,
    sections: Vec<Section<'a>>,
    /// Link names with the place and the target, as Markdown resolves them.
    links: Vec<(String, usize, String)>,
    /// A comment or code block without an end.
    unclosed: Option<(usize, &'static str)>,
}

impl<'a> Document<'a> {
    fn read(text: &'a str) -> Self {
        let mut document = Self {
            text,
            starts: std::iter::once(0)
                .chain(text.match_indices('\n').map(|(at, _)| at + 1))
                .collect(),
            intro: Vec::new(),
            sections: Vec::new(),
            links: Vec::new(),
            unclosed: None,
        };
        let parser = Parser::new_ext(text, Options::empty());
        for (label, link) in parser.reference_definitions().iter() {
            document.links.push((
                label.to_string(),
                document.line(link.span.start),
                link.dest.to_string(),
            ));
        }
        let events: Vec<(Event<'a>, Range<usize>)> = parser.into_offset_iter().collect();
        let mut at = 0;
        while at < events.len() {
            let end = block_end(&events, at);
            document.block(&events[at..end]);
            at = end;
        }
        let length = text.len();
        let next: Vec<usize> = document
            .sections
            .iter()
            .skip(1)
            .map(|section| section.span.start)
            .chain([length])
            .collect();
        for (section, end) in document.sections.iter_mut().zip(next) {
            section.span.end = end;
        }
        document
    }

    /// The line of a place in the text, counted from 1.
    fn line(&self, at: usize) -> usize {
        self.starts.partition_point(|start| *start <= at)
    }

    /// Take in one top-level block, given as its events.
    fn block(&mut self, events: &[(Event<'a>, Range<usize>)]) {
        let Some((Event::Start(tag), span)) = events.first() else {
            return;
        };
        let source = &self.text[span.clone()];
        let line = self.line(span.start);
        let block = match tag {
            Tag::Heading { level, .. } => {
                let raw = source.lines().next().unwrap_or_default().trim();
                let starts_version = *level == HeadingLevel::H2
                    || (*level == HeadingLevel::H1 && loose_version(raw).is_some());
                if starts_version {
                    self.sections.push(Section {
                        line,
                        raw,
                        heading: if *level == HeadingLevel::H2 {
                            Heading::read(raw)
                        } else {
                            Heading::Other
                        },
                        span: span.clone(),
                        blocks: Vec::new(),
                    });
                    return;
                }
                if *level != HeadingLevel::H3 {
                    return;
                }
                let name = raw.trim_start_matches('#').trim_end_matches('#').trim();
                Block::Heading { line, name }
            }
            Tag::HtmlBlock => {
                if source.trim_start().starts_with("<!--") && !source.contains("-->") {
                    self.unclosed.get_or_insert((line, "comment"));
                }
                return;
            }
            Tag::CodeBlock(kind) => {
                if matches!(kind, CodeBlockKind::Fenced(_)) && !fence_closed(source) {
                    self.unclosed.get_or_insert((line, "code block"));
                }
                Block::Code
            }
            Tag::List(_) => {
                let mut entries = Vec::new();
                let mut at = 1;
                while at < events.len() {
                    let end = block_end(events, at);
                    if let (Event::Start(Tag::Item), span) = &events[at] {
                        entries.push(Entry {
                            source: &self.text[span.clone()],
                            text: self.prose(&events[at..end]),
                        });
                    }
                    at = end;
                }
                Block::List(entries)
            }
            _ => {
                let prose = self.prose(events);
                if prose.is_empty() {
                    return;
                }
                Block::Text(prose)
            }
        };
        match self.sections.last_mut() {
            Some(section) => section.blocks.push(block),
            None => self.intro.push(block),
        }
    }

    /// The words of a block, with code, comments and addresses apart.
    fn prose(&self, events: &[(Event<'a>, Range<usize>)]) -> wording::Prose {
        let span = events.first().map_or(0..0, |(_, span)| span.clone());
        let lines = self.text[span.clone()]
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        let mut prose = wording::Prose::new(self.line(span.start), lines);
        let mut quiet = 0_usize;
        for (event, span) in events {
            match event {
                Event::Start(Tag::CodeBlock(_)) => quiet += 1,
                Event::End(TagEnd::CodeBlock) => quiet = quiet.saturating_sub(1),
                Event::Start(Tag::Link {
                    link_type: LinkType::Autolink | LinkType::Email,
                    ..
                }) => prose.address(),
                Event::Text(text) if quiet == 0 => prose.words(self.line(span.start), text),
                Event::Code(code) => prose.code(self.line(span.start), code),
                Event::SoftBreak
                | Event::HardBreak
                | Event::End(TagEnd::Paragraph | TagEnd::Item) => prose.gap(),
                _ => {}
            }
        }
        prose
    }

    fn all_blocks(&self) -> impl Iterator<Item = &Block<'a>> {
        self.intro
            .iter()
            .chain(self.sections.iter().flat_map(|section| &section.blocks))
    }

    /// The line and the target of the link named after a version.
    fn link(&self, name: &str) -> Option<(usize, String)> {
        self.links
            .iter()
            .find(|(label, _, _)| label == name)
            .map(|(_, line, target)| (*line, target.clone()))
    }

    /// Whether any heading names this version, in whatever form.
    fn holds(&self, name: &str) -> bool {
        self.sections
            .iter()
            .any(|section| loose_version(section.raw) == Some(name))
    }

    /// The link lines of versions often stand together below the last
    /// version, so a new one there must not make that version a new one.
    fn signature(&self, section: &Section<'_>) -> Signature {
        let text = self.text[section.span.clone()]
            .lines()
            .filter(|line| !is_version_link(line))
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n");
        let link = match &section.heading {
            Heading::Version { name, .. } => self.link(name).map(|(_, target)| target),
            _ => None,
        };
        (text.trim_end().to_string(), link)
    }

    fn structure(&self) -> Vec<StructureFault> {
        let mut faults = Vec::new();
        let mut first: Vec<(&str, usize)> = Vec::new();
        let mut above: Option<&str> = None;
        let mut unreleased: Option<usize> = None;
        for section in &self.sections {
            let line = section.line;
            match &section.heading {
                Heading::Other => {}
                Heading::Unreleased => {
                    if let Some(there) = unreleased {
                        faults.push(StructureFault {
                            key: "double Unreleased".into(),
                            line,
                            what: format!(
                                "`Unreleased` stands here a second time, after line {there}"
                            ),
                            form: "keep one `## [Unreleased]`, above all versions".into(),
                        });
                    } else if let Some(above) = above {
                        faults.push(StructureFault {
                            key: "low Unreleased".into(),
                            line,
                            what: format!("`Unreleased` stands below version {above}"),
                            form: "move `## [Unreleased]` above all versions".into(),
                        });
                    }
                    unreleased.get_or_insert(line);
                }
                Heading::Version { name, .. } => {
                    if let Some((_, there)) = first.iter().find(|(other, _)| other == name) {
                        faults.push(StructureFault {
                            key: format!("double {name}"),
                            line,
                            what: format!(
                                "version {name} stands here a second time, after line {there}"
                            ),
                            form: format!("keep one `## [{name}]` and join the entries there"),
                        });
                        continue;
                    }
                    first.push((name, line));
                    if let Some(higher) = above {
                        if version::is_older(higher, name) == Ok(true) {
                            faults.push(StructureFault {
                                key: format!("order {higher} {name}"),
                                line,
                                what: format!("version {name} stands below the older version {higher}"),
                                form: format!("move `## [{name}]` above `## [{higher}]`; the newest version comes first"),
                            });
                            continue;
                        }
                    }
                    above = Some(name);
                }
            }
        }
        if let Some((line, kind)) = self.unclosed {
            faults.push(StructureFault {
                key: format!("open {kind}"),
                line,
                what: format!("a {kind} starts here and never ends, so nothing below it is read"),
                form: if kind == "comment" {
                    "end the comment with `-->`".into()
                } else {
                    "end the code block with a line of the same marks it starts with".into()
                },
            });
        }
        faults.sort_by(|a, b| a.line.cmp(&b.line).then(Ordering::Equal));
        faults
    }
}

/// The end of the block that starts at `at`, as an index past its last event.
fn block_end(events: &[(Event<'_>, Range<usize>)], at: usize) -> usize {
    let mut depth = 0_usize;
    for (index, (event, _)) in events.iter().enumerate().skip(at) {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
        if depth == 0 {
            return index + 1;
        }
    }
    events.len()
}

fn fence_closed(source: &str) -> bool {
    let mut lines = source.lines().map(str::trim);
    let open = lines.next().unwrap_or_default();
    let Some(mark) = open.chars().next() else {
        return true;
    };
    let length = open.chars().take_while(|c| *c == mark).count();
    lines
        .next_back()
        .is_some_and(|last| last.chars().count() >= length && last.chars().all(|c| c == mark))
}

/// The version a heading names in any common form: `## [1.2.3] - ...`,
/// `## 1.2.3`, `# v1.2.3 (2026-12-23)`.
fn loose_version(raw: &str) -> Option<&str> {
    let text = raw
        .trim_start_matches('#')
        .trim_start()
        .trim_start_matches('[');
    let text = text.strip_prefix('v').unwrap_or(text);
    let end = text
        .find(|c: char| c.is_whitespace() || matches!(c, ']' | '(' | ':' | ','))
        .unwrap_or(text.len());
    version::is_parseable(&text[..end]).then_some(&text[..end])
}

/// A line such as `[1.2.3]: https://...` or `[Unreleased]: https://...`.
fn is_version_link(line: &str) -> bool {
    line.trim_start()
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]:"))
        .is_some_and(|(name, _)| name == "Unreleased" || version::is_parseable(name))
}

#[cfg(test)]
mod tests;
