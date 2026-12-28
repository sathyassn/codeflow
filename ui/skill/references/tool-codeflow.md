# CodeFlow

Checks the rules of a repository and shows work to the person who decides.

- Terminal output is the first surface. A page opens when somebody must read or decide.
- Shows the views for **one** repository. The same views in Agent Fleet show all.
- Order of a command answer: name, state, detail, next command. The wrong lines come last, where the eye stops.
- One guide for judging failures.
- A page made by CodeFlow never answers for a merge or a release. It says where.

## Use cases

| Case | What the reader needs | Template | Example |
|---|---|---|---|
| Board of one repository | Shows progress, pace, due dates and tasks of one repository. | `board` | `examples/cf-board.html` |
| List with groups | Finds one task among many. A closed group still shows what is overdue. | `list` | `examples/cf-list.html` |
| Epic | Shows whether a group of tasks will meet its date and what blocks it. | `epic` | `examples/cf-epic.html` |
| Task and its record | One task: what it is for, where it stands, what proves it is done. | `epic` | `examples/cf-epic.html` |
| Full test result | Shows the result of a long test, what failed and what to run next. | `test` | `examples/cf-test.html` |
| Review with findings | Shows the result of a review and each finding with its place and severity. | `review` | `examples/cf-review.html` |
| Plan | Shows order, size and dates before work starts, and later whether they still hold. | `plan` | `examples/cf-plan.html` |
| Decision record | Records what was decided, why, and when to review it. | `decision-record` | `examples/cf-decision.html` |
| Estimate | Shows how long something will take, as a range with its probability. | `estimate` | `examples/cf-estimate.html` |
| Doctor | Checks a repository and names the next command. | `terminal.txt` | `examples/cf-doctor.txt` |
| Update | Updates a repository. Shows what will change and asks once. | `terminal.txt` | `examples/cf-update.txt` |
| How a failure is judged | Which failure stops the merge, and which may wait. | `compare` | `examples/cf-review.html` |
| Command output | What the command did, and the next command. | `terminal.txt` | `examples/cf-doctor.txt` |
| How a change is merged | The way of one change, in one picture. | `explainer` | `examples/ow-explainer.html` |
| Front page | What it is and where to start, in one look. | `docs-front` | `examples/dp-front.html` |

## Not drawn yet

- **Two versions of a record in conflict.** The tool stops there today and has no page. It will be drawn when the page is planned.
