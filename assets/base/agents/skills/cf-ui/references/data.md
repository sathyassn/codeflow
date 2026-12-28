# Data: where it comes from, how old it is

## Who holds which fact

| Fact | Written down in |
|---|---|
| Task, epic, state, priority, target date | the record in CodeFlow (target date from 4.4.0, first on epics) |
| Day it was merged | the merge in Git, never the day the task was closed |
| Place in the queue | the queue of Agent Fleet |
| Sessions, scheduled jobs, health, requests, answers | Agent Fleet |
| Documents and due dates | the index of Lore |
| Pull requests, checks | GitHub |

A page **reads** these. It keeps no second copy, and it writes nothing back but an answer.

## Verified, Reported, Unknown

**A state is always Verified or Unknown. Only notes, causes and estimates can be Reported.**

| Kind | Fields in `basis` |
|---|---|
| `verified` | `source` and `at`, the time of the read |
| `reported` | `by`, a role, and `at`, the time of the note |
| `unknown` | `source` and `at`, the last good read, when there was one |

```
{ "state": "merged", "basis": { "kind": "verified", "source": "own Git", "at": "2026-12-25T12:54:00-05:00" } }
```

- A missing `basis` is shown as Unknown.
- "Too old" has one limit for each source. The tool sets it in one place and shows it under "Data sources".
- A state from a source that is too old stays visible. Its mark changes to Unknown, with the last time.

## How often

| Source | Read again |
|---|---|
| own Git | after a change, at most every 30 seconds |
| GitHub | every 5 to 10 minutes, or by the button |
| Lore | when its page opens |

- Each repository on the page says **the source and the time**: "own Git 12:54".
- A read that failed keeps the last state, marked old: "old, GitHub as of 09:10". It never turns into zero.
- If you only know since when it fails, say that: "not read since 11:05". Do not claim a last good time you do not have.
- A page that was made once says when: "Updated 25 Dec, 12:54". With several sources it is the oldest good reading. If one could not be read, say it beside the numbers it touches, not only at the end.

```html
<span class="cfc-fresh"><i class="cfc-icon" data-icon="refresh-cw" aria-hidden="true"></i>own Git 12:54</span>
<span class="cfc-fresh" data-old><i class="cfc-mark" data-state="at-risk" aria-hidden="true"></i>old, GitHub as of 09:10</span>
```

## The data file of the shared views

Board, list, progress, date strip and "What's new" read **one** file. One repository alone is a file with one project, a fleet is a file with several. The view does not know the difference. A small one: `.codeflow/ui/look/data/work.example.json`.

```
{ schema: "cf-work/1", now, projects[], epics[], tasks[], flow, results[] }
```

| In `tasks[]` | Holds |
|---|---|
| `id`, `p`, `t` | number, project, title |
| `st` | `to-do`, `in-progress`, `on-hold`, `needs-review`, `ready-to-merge`, `merged`, `done`: the seven states |
| `pr` | priority: `critical`, `high`, `normal`, `low`; leave it out when there is none |
| `q` | the place in the queue, a number |
| `due`, `by` | the day, and `promised` or `counted` |
| `e`, `o`, `who` | epic, the role that has it, a handle where people are switched on |
| `m`, `c` | day of the merge, day the task was closed |

Leave out what you do not know. The view says "No priority", "No date" or "Unknown". It never guesses.

## The line in a timeline

A thin line marks the moment of the data. Left of it is the past, right of it is planned.

- A page that refreshes itself: "Now".
- A page with saved data: "Data from 12:54", with the time of the reading.
- The words stand above the hours and cover nothing. "Past" stands at the left end, "Planned" at the right end.
