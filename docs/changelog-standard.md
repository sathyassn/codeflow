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
  [Pending entries, local checks and repairs](#pending-entries-local-checks-and-repairs) shows the
  command and the rules. It starts to do so when the old changelog moves to the
  archive, the second step of TSK-1772. Until then the version being prepared
  stays undated here, and old versions stay as they are.

### Pending entries, local checks and repairs

| Fragment rule | Detail |
|---|---|
| Where | Each pull request writes its pending entries in its own fragment under `changelog.d/`, never in `CHANGELOG.md`, so open pull requests never meet in one section (ADR-0082). [Contributing](CONTRIBUTING.md#releasing) has an example and how an older open pull request moves its entries |
| Name | `changelog.d/<name>.md`, the name of letters, digits, `.`, `_` and `-`, by convention the task id (`TSK-264.md`); no other file and no subfolder under `changelog.d/`, except an empty `changelog.d/.gitkeep`, which keeps the folder in Git and is passed over |
| Content | Only the kind headings `### Added`, `### Changed`, `### Deprecated`, `### Removed`, `### Fixed` and `### Security`, each at most once; under each, one or more labelled entries, each directly after its impact marker. No other `#` line, no text outside an entry, no `legacy-group` marker |
| Composition | `release.py` composes the fragments into the pending section every check reads: the kinds in the order above, empty kinds left out; under each kind the breaking entries first, those with a `major` impact or a label that starts with `Breaking:`, then the others; both by file name in byte order, then in file order. Its version is the published baseline bumped once by the highest impact. Zero-pad numbered names, as `000-01` |
| One carrier | A tree holds its pending entries in fragments or in one written pending section, never both; `check-pr` and `check-state` refuse both, naming the fragments and `assemble` |
| A refusal | Names the fragment: a label two fragments share, a heading or kind it does not allow, an entry without a heading, marker or label, or a misnamed file |
| `sync` | Stamps the version the fragments bump to and writes no section. Like `assemble`, it refuses a version whose section is too large to publish, and a `Cargo.toml` in which it cannot replace the version and nothing else, before its first write |
| `assemble` | `python3 scripts/release.py assemble --repository sathyassn/codeflow` writes the composed section into `CHANGELOG.md` above the newest published section, removes the fragments and runs `sync`. In a repository with a changelog archive, described below, it also needs `--date YYYY-MM-DD --summary-file <file>`, and writes them with the comparison link; without an archive it refuses both options. Its PR declares `Impact: none`: every entry keeps its label, impact and bytes. Run it last, just before publication: a PR that adds an entry after it lands writes into the section again, or runs `assemble` itself |
| One run at a time | `sync` and `assemble` share one lock for each work folder. While one runs, a second is refused and changes nothing. The lock ends with its process, also when that is killed. It is the file `codeflow-release.lock` in the folder's Git directory, and the file may stay there |
| Whole files | Both commands write `CHANGELOG.md` and `Cargo.toml` to a temporary file and rename it, so each is the old file or the new one, never a part. Save nothing in these two files while a command runs: a change saved after the command has read the file can be overwritten. `assemble` removes the fragments only when `CHANGELOG.md`, read again, holds their exact entries. It moves each one to a private name first and compares it once more. A fragment that changed in the meantime goes back under its name, and the run stops and says what to do |
| A fragment added during the run | `assemble` reads the fragments once. One added later is not in the text and stays where it is, and the answer names it under `added_later`. Move its entries into the new section and remove it, because a tree holds pending entries in one carrier |
| Publication | `release-notes`, which the dispatch runs, refuses a source that still holds a fragment |

With an archive, a stopped `assemble` is finished by running the same command
again:

| The run stopped | What is there | The next run |
|---|---|---|
| Before `CHANGELOG.md` was replaced | The old file, and after a kill perhaps `.CHANGELOG.md.<random>.partial` | Starts again. It leaves the partial file and names it under `left_in_place` in its answer, because a person may have made it. Look at it, then delete it |
| Between two fragments | The new section and the fragments not yet removed; `check-state` refuses this tree | Removes a fragment only when the section holds all its entries unchanged, also when only `none` entries are left; refuses another date or summary |
| Between two fragments, in a repository without an archive | The new section and the fragments not yet removed | Can need a repair by hand: it accepts the section only when the fragments left compose all of it. If it refuses, check that the section holds their entries, remove them and run the command again |
| By a kill, just as a fragment was moved | `changelog.d/.<name>.md.<random>.removing` with the fragment's text | Refuses the misnamed file. Delete it if it is empty; otherwise rename it to `<name>.md`. If that file is there again, bring the two together, keep the edits and remove the `.removing` file. Then run the command again |
| Before `sync` ended | The new section and old version stamps, `Cargo.toml` old or new as a whole | Runs `sync` |

**A changelog with an archive.** The archive, `CHANGELOG-ARCHIVE.md`, is the old
changelog and never changes, and `CHANGELOG.md` follows the
[changelog standard](changelog-standard.md). A repository has an archive when
`changelog` in its `.release/config.json` names it: `archive`, its file name;
`archive_sha256`, the SHA-256 of its bytes; and `repository`, the address the
comparison links start with. The tool reads this from the tree it judges.
Until then the rules for one file hold, and a file named
`CHANGELOG-ARCHIVE.md` without the setting is refused. The reasons are under
[Why the old changelog is an archive](#why-the-old-changelog-is-an-archive).
With an archive, `check-pr`, `check-state`, `sync` and `assemble` refuse a tree
that breaks one of these rules, and change nothing:

| Rule | Detail |
|---|---|
| Plain files | Both are ordinary UTF-8 text files in the top folder. A missing or empty file, a link, a folder, a submodule and an executable file are refused, in a commit and in the working folder. Where git ignores the executable bit of the folder (`core.fileMode` is off), the one in its index counts |
| The archive stays | Its bytes have the SHA-256 the setting names, also those of a version that is not released yet. Only `check-pr` compares it with the target: it is byte for byte the same, and the pull request that adds it copies the target's `CHANGELOG.md` unchanged. It is never replaced or removed |
| The setting stays | Once the target has an archive, `check-pr` refuses any change of `changelog` in `.release/config.json`: the name, the digest and the address. So the comparison links keep their address too, also when the project moves |
| Released text | A release from before the archive has its text in the archive. A later release fixes both files: the archive, and every released version `CHANGELOG.md` held. The link lines of a version, such as `[guide]: docs/guide.md`, are part of its text; only its own comparison link is not. A named link in a frozen version also keeps its target when its definition stands elsewhere in the file. A new link needs another name |
| Names of versions | The heading of a version is a link by its name, so only the comparison line at the end of its own section defines that name. A version name in brackets with a colon behind it is refused everywhere else in `CHANGELOG.md` and in a fragment, for every version: in a quote, a list or a footnote, indented, and also in a sentence or an example. Give the link another name, such as `[version 2.0.0]`, or leave out the colon |
| Quoted link definitions | Definitions of other names in a quote, such as `> [guide]: docs/guide.md`, are also checked by eye: the tool does not notice when two for one name, outside the frozen version, change places |
| Rewritten versions | A released version may stand in `CHANGELOG.md` as a rewrite when the archive holds its original. It needs no impact comments. Once it is on `main` it is frozen too |
| Order | Newest first and no version twice, inside each file. A version may stand once in each |
| Form of `CHANGELOG.md` | A link to the archive before the first version; for each version a real date, a summary before the first group, and exactly one link line that compares it with the published version before it. An older version without a verified public release was withdrawn and is skipped, also when its tag is still there. The local checks do not ask the host and count each local stable tag as published |
| Links | A link into the archive leads to one of its headings. `CHANGELOG.md` defines each link name once, because a reader follows only the first definition. Every relative link in the archive leads to a file, so a page it links to stays or leaves a page behind. A symbolic link does not count as a file, whatever it leads to |

`check-pr` matches pending entries by label.

| Case | How `check-pr` treats it |
|---|---|
| Identity | A pending entry is identified by its bold label (`- **Label.** text`), which is unique among pending entries. A duplicate or an unlabelled entry blocks |
| Legacy group | The bounded legacy group keeps its explicit identity (`legacy:pre-policy-v3`) |
| Extent | An entry is the whole bullet as Markdown renders it, including unindented lines that continue its paragraph |
| Comparison | The checker cannot prove that a change keeps an entry's meaning, so entries compare byte for byte and a rewrap is an edit too. In code and nested Markdown, whitespace carries meaning |
| A new label | An addition |
| A missing label | A withdrawal, which needs the `Withdrawal` field. Removing a fragment withdraws its labels |
| A changed body or impact under a kept label | An edit of that item, assessed at its impact like an addition, whatever the declaration |
| The entry moves under another heading, or between a fragment and the written section, with its bytes unchanged | Not an edit |
| A lowered impact | Needs `Withdrawal` |
| A renamed label | A withdrawal plus an addition |
| A note outside entries, such as the upgrade steps | Carries no impact and is judged in review |

Three planes check release state, from cheapest to authoritative:

| Plane | What runs | Blocks |
|---|---|---|
| Pre-push | `release.py preflight` for each pushed branch | only a push that breaks a release tree its base kept valid, also with a version too large to publish |
| `codeflow integrate` | `release.py check-state --structural` in the test stage | an invalid tree |
| CI, `codeflow-release.yml` | `release impact` (full `check-pr`) on pull requests; `release state` on pushes to `main`; a line push starts no run | yes |

The first two planes are the local planes:

| Local plane rule | Detail |
|---|---|
| Where they run | Only in a project whose `.codeflow/project.toml` sets `release.backend = "codeflow"` and that carries `scripts/release.py` |
| What they judge against | The recorded bootstrap and the local stable tags. They say "not checked against the host" |
| Published tags | Every local stable tag counts as published, so a pending version never reuses one |
| Preflight range | The branch against its pull request target: a task branch's `integration_target`, else `main` |
| PR draft | Set `CODEFLOW_PR_DRAFT` to the saved body path; the hook passes it as `--body-file`. Direct preflight runs also accept `--body-file` |
| Declaration warnings | With a readable draft, preflight runs the shared PR verdict against its local baseline and range. Marker-floor and entry-equality errors name the rule and warn without blocking. Without a body it says these rules were not checked; an unreadable or invalid body warns |
| Limits | Preflight does not read host state or prove the target is current. Use `check-local` with a fetched target for the hosted verdict |
| Missing entry warning | The preflight warns when that range touches behavior paths with no pending entry added or edited, in a fragment or the section, and no `Impact: none` in the local PR draft named by `CODEFLOW_PR_DRAFT` |
| Work in progress | A missing entry never blocks a work-in-progress push |
| Base already invalid | The preflight only warns, so it does not catch every new break there. The pull request job does |
| Behavior paths | Every path outside `docs/`, `project-management/` and the record templates, with the skill trees always included |
| Path table | `crates/codeflow-core/src/workgraph/path_sets.toml`, which `codeflow ci` also reads for the adopter-facing set |

**Typed repair.** When the base fails its own release state and the proposed
merge passes, `check-pr` accepts a PR that changes only `CHANGELOG.md`, its
fragments and the version stamps of the coupled files. Any other PR onto a broken base is
refused until the repair lands.

| Typed repair rule | Detail |
|---|---|
| Coupled files | `Cargo.toml`, `Cargo.lock`, `.codeflow/project.toml`, `.codeflow/manifest.json`, `AGENTS.md`, `CLAUDE.md`, and the managed baselines of the last two with their manifest hashes, which `sync` writes together |
| Configuration | Comes from the base, so a repair that changes `.release/config.json` is refused. The output names the invariant repaired |
| Pending entries | A repair keeps every existing pending entry byte for byte. It may remove a whole fragment, a withdrawal of its labels, and never edits one. An edit waits for its own PR |
| Changelog archive | A repair may put back only the archive whose SHA-256 the configuration names |
| Rewritten versions | A repair never changes the words of a rewritten version or where its links lead, only its heading and its own comparison link. A changelog too broken to parse is read heading by heading. When the check cannot show that each released text stays the same, as after a lost heading or with two different texts for one version, it refuses the repair, and a person has to decide |
| Baselines and manifest | When a repair touches a managed baseline or the manifest, each baseline carries the one managed stamp of the release version and the manifest records its exact hash |
| Still enforced | Published sections are held to their exact public source. Version non-reuse and the impact floors still apply |
| Authority for history | The base is always judged by the configuration it carries. A PR never supplies the authority for the history it is judged against |
| Older shape | One older shape is read: a bootstrap record without its comparison tree, as `main` carries |
| Older shape tree | Its tree is derived from the recorded comparison commit when the tag carries the same tree, and the output says so |
| Other configuration | Any other configuration the checker cannot read refuses the PR |
| Checker version | A PR runs the checker in its own merge tree, so a line whose checker predates the typed repair cannot take a green repair PR. The TSK-106 review record replays that case |

**Errata.** Published sections stay byte-frozen. A correction is a dated
note in the `## Errata` block of `CHANGELOG.md`, before the first version
section, written as `- YYYY-MM-DD, X.Y.Z: note` and naming a published version.
With an archive, the version may stand in either file but not be a withdrawn one,
and an erratum from before the archive stays there.

#### Why the old changelog is an archive

Decided on 23 December 2026 (TSK-1772). The old changelog moves to
`CHANGELOG-ARCHIVE.md` byte for byte and never changes again. `CHANGELOG.md`
starts anew by the [changelog standard](changelog-standard.md) and may hold a
released version in new words when the archive holds its original.

| Decision | Reason |
|---|---|
| Keep the old text in an archive and rewrite beside it | The old entries describe source code, checks and task numbers, and readers could not use them. Each new statement can still be checked against its original |
| The configuration names the SHA-256 of the archive | A release from before the archive does not hold it, and the archive may hold a version that is not released yet. With the digest, every check sees a change of the archive alone. When both are changed together, in text no release holds yet, only `check-pr` sees it, which has a target to compare with |
| The tree that is judged says whether it has an archive | The job `trusted: release impact` judges a pull request with the `release.py` and the configuration of the default branch, and the pull request that adds the archive changes that configuration |
| `assemble` takes the date and the summary | The standard asks for both and for a comparison link. The date is the day the release was prepared. Nothing compares it with the clock, so a stopped publication can be tried again from the same source |
| The tool lands first, the archive in a second pull request | The job `release impact` runs the pull request's own `release.py`, and `trusted: release impact` that of the default branch. The one from before this decision refuses an archive |

What this changes:

| Where | Change |
|---|---|
| ADR-0062, only with an archive | The pending heading has a date once `assemble` has written it. Released text stays frozen |
| ADR-0082, only with an archive | `assemble` also writes the date, the summary and the link. Pending entries still live in fragments |
| Order of entries, also without an archive | In each group breaking entries stand first |
| Checks before the first write, also without an archive | `assemble` checks the released text. `assemble` and `sync` check the size of the new version and the new text of `Cargo.toml` |
| Size of a version, also without an archive | The pre-push preflight and `verify-publication` check it too, as `check-pr` and `check-state` already did |
| Runs of `sync` and `assemble`, also without an archive | One at a time in a work folder. `Cargo.toml` is replaced as a whole. Fragments go only after `CHANGELOG.md` was read again |
| Links in released text, also without an archive | Where a named link leads is part of the released text. Without an archive the links named after a version or `Unreleased` stay outside it, because the old changelog keeps them together at its end |
| `assemble` without a fragment, also without an archive | It runs `sync` when the version stamps or the heading are not those of the entries, which it did not do before |

What it costs:

| Cost | Detail |
|---|---|
| Two files | A reader finds the original of an old version in the archive |
| Linked pages | A page the archive links to can only be removed when a page stays in its place |
| The address | When the project moves to another address, the comparison links keep the old one. To change it, a person has to decide and change the tool first |
| Mistakes | A mistake in a rewritten version on `main` is corrected by an erratum |
| One check | When someone changes the archive and its digest together, in text no release holds yet, only `check-pr` sees it: it compares both trees, while `check-state` reads one |
