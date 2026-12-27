### Fixed

<!-- codeflow:release-impact minor -->
- **A review you have not sent is kept when the window closes, when the agent
  runs `codeflow present close`, when the agent's process ends, and when the
  computer sleeps.** The service saves your notes with their pictures, the
  verdict and the summary with the session, readable only by you, and
  `codeflow present show <session-id>` brings them back. A closed review that
  holds such a draft opens again, and the agent sees a `session_reopened`
  event in `codeflow present responses list`. The page asks before the window
  closes only while something is not saved yet, and says so when a save
  fails. A review with a saved draft is not closed for being idle. One window at
  a time saves the draft and can send or end the review; a second window
  opened only to look takes nothing. A read-only window keeps what it shows
  and offers **Edit here**, which loads the saved draft and keeps the words
  it had not saved in a block "Not saved from this window" with a Copy
  button. A stored review is taken out of the draft in the same step, so it
  is never sent twice.
  The raw service bundle limit is 1,150,000 bytes to accommodate draft recovery.
