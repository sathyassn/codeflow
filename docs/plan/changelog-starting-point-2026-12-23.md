# How a repository starts with the changelog standard

Status: decided on 23 December 2026. This page says how a repository moves to the
[changelog standard](../changelog-standard.md) when its old entries do not follow
it.

## Decision

**First archive the old file unchanged and start a clean one. Then rewrite the
released versions by the standard.** Both steps belong to the same task, and the
rewrite has its own date: 26 December 2026 for CodeFlow (TSK-1772), 29 December
2026 for the other repositories. The archive keeps the original text.

| | Archive first, then rewrite | Rewrite without an archive |
|---|---|---|
| Before the first new version | One rename and one new file | Every old entry; 579 in CodeFlow |
| A wrong statement in a rewritten version | Can be checked against the archive | The original is only in the Git history |
| Weak point | Two files | The first useful result comes late |

Where a repository has hundreds of old entries, a rewritten version may be short:
the summary, the breaking changes, the few entries a user noticed, and the link
to the archive.

## How a repository starts

1. **No `CHANGELOG.md` yet:** create it from the empty template. There is no
   archive and no link to one. Go on with step 4.
2. Otherwise rename `CHANGELOG.md` to `CHANGELOG-ARCHIVE.md` without an edit. It
   stays in the same folder, so its links keep working. If a file with that name
   exists, stop and look at it first; never overwrite it.
3. Create `CHANGELOG.md` from the template, with the link to the archive.
4. Write the next version by the standard.
5. In a repository with CodeFlow, turn the check on, as described below, once a
   release with the check is installed. Until then a person reviews the result.
6. If there is an archive, rewrite the released versions in `CHANGELOG.md` by the
   date above.

If the old text lacks a version's date or number, look at the tag, then at the
release page, then at the merge commit. If none of them gives the date, write
`date unknown`, never a guess. If none gives the number, the text stays only in
the archive.

A repository without CodeFlow leaves out step 5, and a reviewer checks the
result. One that already follows the standard needs only step 5. CodeFlow itself
cannot do step 2 or 3 with today's release tool; TSK-1772 changes the tool first
and then does both steps.

## What exists today, and what is missing

| Part | Today | Missing |
|---|---|---|
| `changelog.d/`, only in CodeFlow's repository | One file per pull request. Unknown or repeated groups are refused, and entries without a bold label or impact comment | A place for the summary |
| `release.py assemble` | Joins the files into one version, groups in the standard's order, entries in a group by file name | Summary, date, comparison link, breaking entries first in their group |
| Protection of released versions | `CHANGELOG.md` must hold the last released version, and the text of released versions must equal the published one. Spaces at the end of a version may differ. The comparison with the published text also ignores link lines that stand together at the end of a version; a link line anywhere else in it counts as text. The pull request check ignores no link line | It cannot read an archive |
| Making the release text | First refuses if a file is left in `changelog.d/`, or if the version is missing from `CHANGELOG.md` or has no text. Then removes impact comments and staging notes, and cuts text that is too long for the host to the bold labels, with a link. Refuses if a comment or note is left over, or the short form is still too long | Nothing reads the wording; people do, before the tag |
| Dash rule | Reads `docs/`, `project-management/` and the skills | Does not read the changelog |
| Other repositories | Release impact fields in pull requests, with CodeFlow | A changelog rule, template and check |

## First the release tool, then the archive (TSK-1772)

CodeFlow needs two pull requests. A required check judges each pull request with
the `release.py` that is on `main`, and today's version refuses an archive.

1. The first changes `release.py`. The tool then accepts a repository with an
   archive and one without. While there is none, today's rules hold.
2. The second starts when the first is on `main`. It adds the archive and the new
   `CHANGELOG.md` with the rewritten versions, and names the archive in
   `.release/config.json`.

When the configuration names an archive, the changed tool checks:

- **A plain file.** `CHANGELOG-ARCHIVE.md` is an ordinary text file in Git, in
  the top folder. A link, a submodule or a file that is not UTF-8 text is
  refused.
- **The same text.** A new archive equals the target branch's `CHANGELOG.md`
  byte for byte.
- **The last released version.** If the last release came before the archive,
  that version must stand in the archive with its published text. If the release
  already has an archive, both files are compared with that release.
- **An archive that already exists.** It stays byte for byte as it is on the
  target branch. It cannot be added a second time, replaced or removed.
- **Rewritten old versions.** A version may stand once in `CHANGELOG.md`, as the
  rewrite, and once in the archive, as the original. A rewrite without its
  original is refused. Duplicates and order are checked inside each file, not
  across both.
- **Links to old versions.** `CHANGELOG.md` links to the archive, every version
  stands in at least one of the two files, and relative links in the archive
  still lead to a file. A link elsewhere in the repository to the heading of an old
  version is changed to the archive. Today there is none.

If one of these fails, or one of the two files is missing, the tool refuses and
changes nothing. Released versions in the new file are protected as before.

## What changes besides

- **`changelog.d/`** stays as it is; its entries follow the standard.
- **`assemble`** takes the summary and the date as input once there is an
  archive, writes them with the comparison link, and refuses to run without them.
  The date is the day the release was prepared. Publication does not compare it
  with the clock, so a stopped release can be tried again from the same source.
  TSK-1772 also makes it put breaking entries before the others in their group.
- **`codeflow update`** brings the standard as the rule file
  `.codeflow/rules/changelog.md`. It never creates or edits a `CHANGELOG.md`. The
  page `docs/changelog-standard.md` then becomes a link to the rule file.
- **`codeflow init`** writes the empty template and an empty `changelog.d/` when
  it sets a project up for the first time. It leaves both out when the top folder
  already holds release notes, and a later `init` never adds them. The folder
  holds an empty `.gitkeep`, because Git keeps no empty folder; a check of the
  folder passes over that file.

## How the check is turned on (TSK-1773)

The check and its key exist since TSK-1773. The rule file named above is still
to come.

- One policy key, `git.changelog_standard`, sets the check to `off`, `warn` or
  `block`. While the key is missing, nothing is checked. A pull request is judged
  by the key on its target branch, so it cannot switch off its own check.
- **An update never adds the key.** The key is not in the policy file CodeFlow
  ships; an update adds only keys that are. This also holds for new repositories.
- The repository adds the key itself in step 5. Before that, every `codeflow`
  that reads its policy must know the key: the program on each computer and the
  version its CI uses. An older one refuses the whole policy file, even when the
  key says `warn`.
- We recommend `warn` until the first version by the standard is released, then
  `block`.

## What the check does

It runs in `codeflow ci` and reads `CHANGELOG.md` and, if there is one, the
archive:

- **For `CHANGELOG.md` only:** the rules for date, link, summary, groups and the
  form of entries. They are checked for versions that the pull request adds or
  changes. The originals in the archive stay word for word as they were released.
- **For both files:** no version stands twice, and the newest comes first. Each
  file is checked by itself, so a rewritten version and its original in the
  archive are no duplicate.

The check accepts `date unknown` only where the archive holds the original.
In CodeFlow it does not occur: every released version from 2.0.0 on has a tag,
and its rewritten heading takes the date of that tag, in UTC. `release.py`
therefore reads and writes real dates only.

| Refuses, because the file itself shows it | Only warns |
|---|---|
| A version that stands twice in the same file, or out of order there | A summary outside 2 to 5 lines |
| A version in `CHANGELOG.md` without a date, a link or a summary | An entry longer than two sentences |
| An unknown, repeated, empty or misplaced group in `CHANGELOG.md` | A task or decision number, a source code path, or a dash |
| A changed or removed archive | A heading in a form it does not know |
| | A pull request declared as breaking without a **Breaking:** entry |
| | A shipped change without an entry |
| | Anything it finds in `changelog.d/` |

The last three need more than the changelog: the entry may stand in `changelog.d/`
or be written later by a release tool. The two about a missing entry come only
where the check is given the pull request text, and `Impact: none` there answers
the second one.

Three points were settled when the check was built:

- A double or misplaced version that the file had before the change is only a
  warning. An archive must not be edited, so a refusal could never be cleared.
- A changed changelog that is a folder, a link, over 8 MiB, not UTF-8 text or cannot
  be read is refused. So is a comment or code block that never ends, because it
  hides what follows it. A file the change does not touch is not judged.
- An entry whose words the old changelog already held is not judged again when it
  moves to another version.

Names of customers and people are checked
by the reviewer, because a list of forbidden names would publish them.

The check knows these forms:

| Part | Form |
|---|---|
| Version | `## [1.2.3] - 2026-12-23`; `## [1.2.3]` alone is a version without a date |
| Rewritten version whose date is not known | `## [1.2.3] - date unknown`; only when the archive holds the original |
| Version before the final one | `## [1.2.3-rc.1] - 2026-12-23`; it is older than `1.2.3`, as Semantic Versioning orders them |
| Withdrawn version | `## [1.2.3] - 2026-12-23 [YANKED]` |
| Not released yet | `## [Unreleased]`, above all versions; it needs no date, link or summary |
| Link | A line `[1.2.3]: https://...` anywhere in the file, with the same text as in the heading |

A heading in another form, such as one a release tool writes, gives a warning and
is not judged further. CodeFlow's own `release.py` accepts only final versions,
without a part such as `-rc.1`, and that stays.

## What it costs

- **TSK-1772:** two pull requests, with the change to `release.py` and its tests
  in the first and the archive in the second; two tests and one scan that name
  `CHANGELOG.md`; and the release configuration, runbook and checklist. The
  reasons stand in `docs/releasing.md`; a decision record that amends ADR-0062
  and ADR-0082 follows later. The old changelog holds 579 entries. The 21 of
  4.2.0 are taken over as they are, with their summary and link; its heading
  still needs the date. The others are rewritten and checked against the old
  text. 4.0.0 and 3.0.0 hold 448 of them and take the short form.
- **TSK-1773:** one rule file, one policy key and one check, with tests.
- **Other repositories:** one small pull request each to start, one with the
  rewritten versions, and with CodeFlow another one to turn the check on, after
  its programs and CI are up to date.
