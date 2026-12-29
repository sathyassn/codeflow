### Fixed

<!-- codeflow:release-impact patch -->
- **A task whose request was squashed can be closed.** The acceptance
  binding also holds when a single commit on the target's first-parent line
  names the request, changes only what the reviewed branch changed, and has
  the reviewed content in every one of those files, or when the review was
  made on the landed commit itself. Later changes by other work do not undo
  it, and a landing of other content is refused naming the first file that
  differs. A change only to other planning records after the review no
  longer counts against it.
