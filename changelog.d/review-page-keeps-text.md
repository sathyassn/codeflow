### Fixed

<!-- codeflow:release-impact patch -->
- **The review page keeps a verdict and a summary when you reload it.** They
  used to come back only if you had also saved a note.

<!-- codeflow:release-impact patch -->
- **End review and Submit review no longer leave out a note that is still being
  saved.** They now wait until the note is saved. If its picture cannot be made,
  the note is sent without it.

<!-- codeflow:release-impact patch -->
- **End review and Submit review no longer pass over a note you are still
  writing.** They now keep the editor open and say that the note is not saved
  yet.

<!-- codeflow:release-impact patch -->
- **Starting a second note while the first is being saved no longer loses the
  second one's text.** The end of a save now closes only its own editor.

<!-- codeflow:release-impact patch -->
- **The review page no longer drops the text of an open note without asking.**
  Turning Comment off or opening another note now says that the note is not
  saved yet. Text you add while the note is being saved stays in the editor, and
  a reload brings the open editor back.
