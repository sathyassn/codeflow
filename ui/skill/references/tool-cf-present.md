# cf-present

An agent shows a page to a person and waits for the answer.

- One page, one question. Say what waits and until when.
- It is built with the React parts. An exported page uses the sheet alone and says "Sample. Nothing is sent."
- Comments have numbers. A new version starts with what changed, not with the page again.
- A closed page stays readable and takes no answers.
- States of an answer: `answers.md`, exactly those five.

## Use cases

| Case | What the reader needs | Template | Example |
|---|---|---|---|
| Plan | An agent shows its plan before it writes code. You approve it or mark a wrong step. | `plan` | `examples/cp-plan.html` |
| Comparison | Compares two or more options. Differences are marked. | `compare` | `examples/cp-compare.html` |
| Decision with an answer | You choose an option and see the state of your answer. | `decision` | `examples/cp-decision.html` |
| Change with comments | Shows a change line by line, with comments on the lines. | `diff` | `examples/cp-diff.html` |
| Form | Asks for several facts at once. Errors show at the field. | `form` | `examples/cp-form.html` |
| New version after comments | Shows what changed after your comments and what is still open. | `revision` | `examples/cp-revision.html` |
| Closed page | Shows what was agreed. The page takes no more answers. | `closed` | `examples/cp-closed.html` |
| Slides | One thought a page, for people who listen. | `explainer` | `examples/ow-explainer.html` |

## Not drawn yet

- **Two pages open at once.** One page for each service today, so nothing to draw yet.
