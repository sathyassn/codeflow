# Changelog standard

A changelog tells the people who use a project what changes for them. This page
says how to write one, for CodeFlow and for every repository that uses it. It
follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## The rules

**Versions**

- The newest version comes first.
- Each version shows its number, its release date as `YYYY-MM-DD`, and a link
  to the comparison with the version before it. The first version links to its
  tag.
- Changes that are not released yet may stand under `Unreleased` at the top.

**Summary**

- Each version begins with a summary of 2 to 5 lines that says what a user
  notices.
- If something breaks, the summary says so.

**Groups**

- After the summary come the groups, in this order: Added, Changed, Deprecated,
  Removed, Fixed, Security.
- Each group appears at most once, and only when it has an entry.

**Entries**

- An entry is one or two plain sentences about what a user notices. A bold
  first sentence counts as one of them.
- A change that no user notices gets no entry.
- An entry names no customer or person. It carries no task, decision or pull
  request number and does not tell how the work went.
- An entry names no path inside the project's own source code. A command, a
  setting or a file that users have in their own repository is fine.
- When one entry needs more room, link to a page that explains it.

**Breaking changes**

- The entry starts with **Breaking:** and stands first in its group. Its first
  sentence says what stops working, its second says what to do.

## One entry, before and after

This entry is from version 4.1.0. It names functions in the source code, checks
and a task number, and a user cannot tell what changed for them:

```markdown
- **Allow pure `origin/main` fast-forward sync of stale `integration/EPC-*` lines.**
  Updated `line_adoption::check_range` and `push_set` so fast-forwarding a
  stale unprotected epic integration line along `origin/<default>` passes
  `work.epic_line` and `git.test_gate_on_push` (with `--baseline-from` omitted
  when `base == head`), while direct commits outside `origin/<default>`,
  diverged lines, and real CI/record failures remain blocked (TSK-1721).
```

The same change by the standard:

```markdown
- **You can bring an outdated epic branch up to date with `main` again.** A
  push that only moves the branch forward to a commit on `main` is no longer
  refused.
```

## Template for a version

Replace the words in angle brackets and delete the groups you do not use.

```markdown
## [<X.Y.Z>] - <YYYY-MM-DD>

<What a user notices in this version, in 2 to 5 lines. Say whether anything
breaks.>

### Added

- <What users can do now.>

### Changed

- **Breaking: <what stops working>.** <What to do about it.>
- <What works differently now.>

### Deprecated

- <What will go away, and what to use instead.>

### Removed

- <What is gone, and what to use instead.>

### Fixed

- <What works again.>

### Security

- <What is protected now, and whether users must act.>

[<X.Y.Z>]: https://github.com/<owner>/<project>/compare/v<previous>...v<X.Y.Z>
```

## Template for an empty changelog

Delete the line about older versions when there is no archive.

```markdown
# Changelog

This file says what changes for the users of <project>, newest version first.
It follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

Versions up to <X.Y.Z> are in the [archive](CHANGELOG-ARCHIVE.md), unchanged.

## [Unreleased]

[Unreleased]: https://github.com/<owner>/<project>/compare/v<X.Y.Z>...HEAD
```

## In CodeFlow's own repository

- Entries that are not released yet stand in `changelog.d/`, one file per pull
  request, so the changelog has no `Unreleased` part.
- The release tool needs a bold first sentence and an impact comment for each
  entry there. [Contributing](CONTRIBUTING.md#releasing) shows the form. The
  comment is not visible to readers.
- The release tool does not accept a date on a version before its release, and
  it refuses every edit of a released version. Until the tool is changed, the
  version being prepared stays undated here.
