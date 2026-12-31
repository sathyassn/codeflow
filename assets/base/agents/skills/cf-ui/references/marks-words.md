# Marks and words

A mark says a state by its **shape**. The word stands beside it, always. Same shape, same word, in every tool.

```html
<span class="cfc-st"><i class="cfc-mark" data-state="running" aria-hidden="true"></i>Running</span>
<span class="cfc-chip" data-state="overdue"><i class="cfc-mark" data-state="overdue" aria-hidden="true"></i>2 days overdue</span>
```

A mark without a word beside it needs `role="img"` and `aria-label`.

| `data-state` | Word | When, exactly | Sign in a terminal | Plain sign |
|---|---|---|---|---|
| `to-do` | To do | agreed, not started | `□` | `[ ]` |
| `in-progress` | In progress | started, not finished | `◐` | `~` |
| `on-hold` | On hold | blocked, or paused by its lead; says why | `┄` | `=` |
| `needs-review` | Needs review | complete on a branch; no approval or full test is recorded | `◇` | `rev` |
| `ready-to-merge` | Ready to merge | on a branch, with a recorded approval and a passed full test | `◈` | `rdy` |
| `merged` | Merged | in main; a last check or the closing note is missing | `◆` | `+` |
| `done` | Done | closed as complete | `■` | `done` |
| `approved` | Approved | checked and passed | `✓` | `ok` |
| `running` | Running | a session works on it this minute | `●` | `*` |
| `planned` | Planned | has a day, not started | `○` | `o` |
| `needs-you` | Waiting for you | only the reader can answer, now | `▨` | `!` |
| `needs-action` | Needs your action | a step of the reader, not due yet | `▽` | `you` |
| `waiting` | Waiting for others | for somebody else | `…` | `-` |
| `overdue` | Overdue | the due date has passed | `▲` | `over` |
| `at-risk` | At risk | may miss its day, or needs a look | `△` | `risk` |
| `failed` | Failed | ended badly, or could not be read | `✕` | `x` |
| `unknown` | Unknown | the source does not say it | `?` | `?` |
| `inactive` | Inactive | nothing moves, nothing is wrong | `·` | `.` |

- The signs are a proposal. They are not tested in real terminals. Print the plain sign when the output is no terminal or cannot show the other.
- **Blue means that work goes on.** On a task it is a session at work, in a bar that counts tasks it is the part in progress.
- **Running and in progress differ.** Running: a session works on it this minute. In progress: a task that is started and not finished.
- **Needs review and ready to merge differ.** Ready to merge: an approval and a passed full test are recorded. Needs review: the work is complete on a branch, and one of the two is missing. A state never claims more than the data shows.
- **Merged and done differ.** Merged: the work is in main. Done: the task is closed too.
- **Merged and approved differ.** Approved: a check or a person passed it.
- **Waiting for you and waiting for others differ.** Waiting for you: only the reader can answer.
- **Needs your action** is a step of the reader that is not due yet. It is not amber.
- A mark says the state once. Do not colour the row as well.

## Where a statement comes from

A quiet mark and a word say whether a statement was read from a source or written by somebody. They have the muted text colour, and no filled chip.

```html
<span class="cfc-basis" data-basis="verified"><i class="cfc-mark" data-basis="verified" aria-hidden="true"></i><b>Verified</b> own Git, 12:54</span>
<span class="cfc-basis" data-basis="reported"><i class="cfc-mark" data-basis="reported" aria-hidden="true"></i><b>Reported</b> Ferry app lead, 11:20</span>
<span class="cfc-basis" data-basis="unknown"><i class="cfc-mark" data-state="unknown" aria-hidden="true"></i><b>Unknown</b> GitHub, last read 09:10</span>
```

| `data-basis` | Word | When, exactly | Sign in a terminal | Plain sign |
|---|---|---|---|---|
| `verified` | Verified | read from Git, a test result or a review record | `§` | `src` |
| `reported` | Reported | written by an agent or a manager | `»` | `say` |
| `unknown` | Unknown | the source is missing or too old | `?` | `?` |

- **A state is always Verified or Unknown. Only notes, causes and estimates can be Reported.**
- Verified shows the source and the time. Reported shows who and when.
- When all rows of a list have the same source, the mark stands once in the header. A row shows its own only when it differs.
- Verified and approved differ. Approved: a review passed. Verified: the statement was read from its source.

## The marks of tools and projects

`<span class="cfc-tool" data-mark="wave" data-c="1" aria-hidden="true"></span>` draws one of 24 marks. `data-c` 1 to 8 gives a project its colour; a tool has none. Sizes: `xs`, none, `m`, `l`. The colour stands only behind this icon, never on a card or a line. The tools: CodeFlow `flow`, cf-present `spark`, cf-docs-portal `compass`, Agent Fleet `lanes`, Workstation Kit `box`, Account switcher `key`, Lore `book`, Our own pages `stack`. All marks: `.codeflow/ui/look/marks.json`. A neutral page icon: `.codeflow/ui/look/icon/page.svg`.

## Icons

`<i class="cfc-icon" data-icon="search" aria-hidden="true"></i>`. All names: `.codeflow/ui/look/icons.json`. In a menu a word stands beside the icon. An icon alone is only for acts everybody knows: search, settings, close, more, collapse, copy, send, reopen.
