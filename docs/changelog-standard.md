# Changelog standard

A changelog tells the people who use a project what changes for them. This page
says how to write one. It holds for every repository of ours, with or without
CodeFlow. It follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/)
and [Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

The first list is the owner's order. The second list is our addition to it.

## The rules the owner ordered

- The newest version comes first.
- Each version shows its number, its date and a link to the comparison with the
  version before it.
- Each version begins with a summary of 2 to 5 lines that says what a user
  notices.
- After the summary come the groups, in this order: Added, Changed, Deprecated,
  Removed, Fixed, Security. Each appears at most once, and only when it has an
  entry.
- An entry is one or two plain sentences about what a user notices.
- An entry names no customer or person and no internal path, and does not tell
  the history of the task.
- A breaking change, and what to do about it, is easy to find.

## What we added

- The date is the day the release was prepared, written as `YYYY-MM-DD`, and it
  stays as written. A rewritten old version takes the date of its tag, in UTC.
  Only when its date cannot be found anywhere does it say `date unknown`; never
  guess a date.
- The first version has nothing to compare with, so it links to its tag.
- Changes that are not released yet may stand under `Unreleased` at the top.
- A breaking entry starts with **Breaking:**. Its first sentence says what stops
  working, its second says what to do. Breaking entries stand before the others
  in their group, and the summary mentions them.
- An entry carries no task, decision or pull request number.
- An internal path is a path in the project's own source code. A command, a
  setting or a file that users have in their own repository is fine.
- A bold first sentence counts as one of the two sentences.
- A change that no user notices gets no entry.
- When an entry needs more room, it links to a page that explains it.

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
- **You can bring an outdated, unprotected epic integration line up to date with
  `main` again.** A push that only moves the line forward to a commit on `main`
  is accepted, unless a check or a work record really fails.
```

## Template for a version

Replace the words in angle brackets and delete the groups you do not use. Leave
out **Breaking:** when nothing breaks.

```markdown
## [<X.Y.Z>] - <YYYY-MM-DD>

<What a user notices in this version, in 2 to 5 lines.>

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

The link of the first version is
`https://github.com/<owner>/<project>/releases/tag/v<X.Y.Z>`. A project on
another host uses that host's addresses.

## Template for an empty changelog

This works before the first release, because it links to no version. The first
`codeflow init` in a project writes it, together with an empty `changelog.d/`.

```markdown
# Changelog

This file says what changes for the users of <project>, newest version first.
It follows [Keep a Changelog 1.1.0](https://keepachangelog.com/en/1.1.0/) and
[Semantic Versioning 2.0.0](https://semver.org/spec/v2.0.0.html).

## [Unreleased]
```

If older versions stand in an archive, add this line before `Unreleased`:

```markdown
Versions up to <X.Y.Z> are in the [archive](CHANGELOG-ARCHIVE.md), unchanged.
```

## Let CodeFlow check new notes

`codeflow ci` can check what a pull request adds to `CHANGELOG.md`. It is off
until you turn it on:

1. Update the `codeflow` program on every computer, and the version your CI
   installs. A version that does not know the key refuses the whole policy file.
2. Add `"changelog_standard": "warn"` under `git` in `.codeflow/policy.json`, in a
   pull request of its own. The check starts with the next pull request.
3. Change it to `"block"` when your first version by this standard is released.

Only new text is checked: a version the pull request adds or changes, and entries
the changelog did not have before. A file the pull request does not touch is not
judged. Each message names the file and the correct form, and the line where the
mistake has one. A file that is gone or cannot be read, and an entry that is
missing, have no line.

| At `block`, refused | Only a warning |
|---|---|
| A new version without a date, an `https` link or a summary | A summary outside 2 to 5 lines, or more than two sentences in an entry |
| A group that is unknown, repeated, empty or out of order | A record or pull request number, a source code path, or a dash |
| A version that now stands twice or out of order | A heading in another form; the text below it is not checked |
| A changed or removed `CHANGELOG-ARCHIVE.md` | A breaking or shipped change without an entry, in a pull request |
| A changelog or archive that is a folder, a link, over 8 MiB or not UTF-8 text | Anything in `changelog.d/` |

A group needs at least one entry with text; a code block or an empty bullet does
not count.

Limits of the check:

- It looks for an `https` link with a host name. A person judges whether the link
  leads to the right comparison. An IPv6 address as the host is not supported.
- In `changelog.d/` it reads only new and changed files that end in `.md`, at most
  200 of them and 8 MiB together. Above that it reads none of them and says so.
- In a file whose lines end with a bare CR, a message may name line 1.

A person still checks what no pattern can: names of customers and people, and
whether the text is true and clear.

## In CodeFlow's own repository

- New entries stand in `changelog.d/`, one file per pull request, until the
  release tool joins them into the next version. So the changelog has no
  `Unreleased` part.
- The release tool needs a bold label that is not empty and an impact comment for
  each entry there. That the label is a full sentence is our writing rule; the
  tool does not check it. [Contributing](CONTRIBUTING.md#releasing) shows the
  form. Readers do not see the comment.
- `release.py assemble` puts breaking entries first in their group. It can
  protect an archive and write a version with its date, summary and link.
  [Releasing](releasing.md#pending-entries-local-checks-and-repairs) shows the
  command and the rules. It starts to do so when the old changelog moves to the
  archive, the second step of TSK-1772. Until then the version being prepared
  stays undated here, and old versions stay as they are.
