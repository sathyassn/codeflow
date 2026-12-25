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

<!-- codeflow:release-impact patch -->
- **A note you emptied is no longer sent with its old text.** End review and
  Submit review now ask about it first, as about any other unsaved edit.

<!-- codeflow:release-impact patch -->
- **Remove now also closes the open editor of that note.** Undo brings the note
  back with the text that was in the editor.

<!-- codeflow:release-impact patch -->
- **Sending a review again after a lost answer and a reload no longer records it
  twice.** The page keeps the number of the review with your draft. On a newer
  revision, or after you withdrew a note of that review, the draft is sent as a
  new review. If the service may lack a picture of the draft, the page keeps the
  draft and says so.

<!-- codeflow:release-impact patch -->
- **A withdrawal, Submit review and End review no longer overlap.** Each waits
  until the one before it is answered, so a note you withdraw no longer takes
  your unsent draft with it.

<!-- codeflow:release-impact patch -->
- **A lost answer is no longer called "Review was not submitted".** The page now
  says that receipt could not be confirmed and keeps your draft. A refusal still
  names its reason.

<!-- codeflow:release-impact patch -->
- **A reload no longer loses a note whose picture is still being made.** The note
  comes back without its picture.
