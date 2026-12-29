### Added

<!-- codeflow:release-impact minor -->
- **CodeFlow closes a finished task when its reviewed work is on the
  default branch.** `codeflow work settle --write` closes a task by itself
  only when its record has one filled acceptance block and no open line,
  the reviewed commit is on the default branch, and the reviewed change is
  still there. It writes status `complete` and a Closeout item
  `- landed: <commit> on <target>, <day>`. A complete task with an
  `Open: AC-n: <why>` line opens again, and an epic closes when its tasks
  are closed and `epic status` accepts the close. Every other task with
  work that names it gets one line: close it or write what is open.
  Nothing is refused for a wrong state: `codeflow validate` reports it as a
  note, and the landing hooks print one line per named task and write
  nothing. A task is named by `(TSK-NNN)` in a commit subject, a `Task:`,
  `Tasks:` or `Refs:` line, or a merged task branch; a plain mention names
  nothing. CodeFlow 4.3.0 and older write nothing: their `work next` shows
  such a task as "merged but not closed".
