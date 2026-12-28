# CodeFlow

Checks the rules of a repository and shows work to the person who decides.

- Terminal output is the first surface. A page opens when somebody must read or decide.
- Shows the views for **one** repository. The same views in Agent Fleet show all.
- Order of a command answer: name, state, detail, next command. The wrong lines come last, where the eye stops.
- One guide for judging failures.
- A page made by CodeFlow never answers for a merge or a release. It says where.

## Use cases

| Case | What the reader needs | Template |
|---|---|---|
| Board of one repository | Shows progress, pace, due dates and tasks of one repository. | `board` |
| List with groups | Finds one task among many. A closed group still shows what is overdue. | `list` |
| Epic | Shows whether a group of tasks will meet its date and what blocks it. | `epic` |
| Task and its record | One task: what it is for, where it stands, what proves it is done. | `epic` |
| Full test result | Shows the result of a long test, what failed and what to run next. | `test` |
| Review with findings | Shows the result of a review and each finding with its place and severity. | `review` |
| Plan | Shows order, size and dates before work starts, and later whether they still hold. | `plan` |
| Decision record | Records what was decided, why, and when to review it. | `decision-record` |
| Estimate | Shows how long something will take, as a range with its probability. | `estimate` |
| Doctor | Checks a repository and names the next command. | `terminal.txt` |
| Update | Updates a repository. Shows what will change and asks once. | `terminal.txt` |
| How a failure is judged | Which failure stops the merge, and which may wait. | `compare` |
| Command output | What the command did, and the next command. | `terminal.txt` |
| How a change is merged | The way of one change, in one picture. | `explainer` |
| Front page | What it is and where to start, in one look. | `docs-front` |

## Not drawn yet

- **Two versions of a record in conflict.** The tool stops there today and has no page. It will be drawn when the page is planned.
