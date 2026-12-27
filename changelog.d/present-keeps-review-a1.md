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
  fails. A review with a saved draft is not closed for being idle. Where two
  windows of one review changed the same note, the summary or a form answer,
  both versions are kept and the other window's is marked.
