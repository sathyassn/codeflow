# How a repository starts with the changelog standard

Status: proposal for the owner's decision. It says how a repository moves to the
[changelog standard](../changelog-standard.md) when its old entries do not follow
it.

## Recommendation

**Archive the old file unchanged and start a clean one.** Rewriting old versions
is optional and can follow later, because the archive keeps the original text.
CodeFlow does both: it archives its 7 released versions, and TSK-1772 rewrites
them.

| | Archive, then start clean | Rewrite only |
|---|---|---|
| Work to start | One rename and one new file | Every old entry; 558 in CodeFlow |
| Risk of a wrong statement about an old version | None | In every rewritten entry |
| Old wording | Linked from the new file | Only in the Git history |
| Weak point | Two files to read | The first useful result comes late |

## How a repository starts

1. Rename `CHANGELOG.md` to `CHANGELOG-ARCHIVE.md` without an edit. It stays in
   the same folder, so its links keep working.
2. Create `CHANGELOG.md` from the template, with the link to the archive.
3. Write the next version by the standard.

The check protects the archive. It accepts a new archive only when it equals the
target branch's `CHANGELOG.md` byte for byte, and refuses every later change. A
repository that already follows the standard does nothing.

## What exists today, and what is missing

| Part | Today | Missing |
|---|---|---|
| `changelog.d/`, only in CodeFlow's repository | One file per pull request. Unknown or repeated groups are refused, and entries without a bold label or impact comment | A place for the summary |
| `release.py assemble` | Joins the files into one version, groups in the standard's order | Summary, date, comparison link |
| Other `release.py` checks | Refuse a wrong version number or order, a date before the release, and any change to a released version | They would refuse TSK-1772 |
| Check of the release text | Refuses internal comments, staging notes and text that is too long | Nothing reads the wording; people do, before the tag |
| Dash rule | Reads `docs/`, `project-management/` and the skills | Does not read the changelog |
| Other repositories | Release impact fields in pull requests | A changelog rule, template and check |

## What changes

- **`codeflow update`** brings the standard with its templates as the rule file
  `.codeflow/rules/changelog.md`, and one policy key for the check. It never
  creates or edits a `CHANGELOG.md`, which belongs to the project. The page
  `docs/changelog-standard.md` then becomes a link to the rule file.
- **`changelog.d/`** stays as it is. Each entry follows the standard when it is
  written, so nothing is rewritten at release.
- **`assemble`** takes the summary and the date as input, writes them with the
  comparison link, and refuses to run without them.
- **Publication** refuses a date that is neither the current day in UTC nor the
  day before. If a release slips further, a small pull request corrects the date.
- **Released text stays protected.** In the pull request that adds the archive,
  the protection moves from the old text in `CHANGELOG.md` to the archive. The
  new text is protected from then on.

## What the later check does (TSK-1773)

It runs in `codeflow ci`, in every repository, and judges only what a pull
request adds or changes. What `release.py` already refuses is not built again.

| Refuses, because a program can be certain | Only warns, because it needs judgement |
|---|---|
| A version without a valid number, or out of order | A summary outside 2 to 5 lines |
| A numbered version without a date, comparison link or summary | An entry longer than two sentences |
| An unknown, repeated, empty or misplaced group | Text that looks like a source code path |
| A CodeFlow record number, such as a task or decision, in an entry | An em or en dash |
| A pull request declared as breaking without a **Breaking:** entry | A shipped change without an entry |
| A changed or removed archive | |

- Names of customers and people are checked by the reviewer. A program cannot
  recognise them, and a list of forbidden names would publish them.
- An existing repository starts with warnings only, and turns refusal on once it
  has started with the standard. CodeFlow and new repositories refuse at once.

## What it costs

- **TSK-1772:** 558 entries to check against the old text, 448 of them in 4.0.0
  and 3.0.0. The same pull request changes `release.py`, two tests and one scan
  that name `CHANGELOG.md`, the release runbook and its checklist, and adds a
  decision record that amends ADR-0062 and ADR-0082. It alters a protection of
  released text, so a reviewer from another model family reads it.
- **TSK-1773:** one rule file, one policy key and one check, with tests. An older
  `codeflow` refuses a policy file with an unknown key, so users must upgrade the
  program before they run `codeflow update`.
- **Other repositories:** one small pull request each. Where another tool writes
  the changelog, it must be set to the standard's groups, or the check stays at
  warnings.
