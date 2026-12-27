### Fixed

<!-- codeflow:release-impact patch -->
- **A closed review is no longer deleted by itself while it holds a review or
  an answer the agent has not fetched, or a draft you have not sent.** When
  the limits under `[retention]` in `.codeflow/present/config.toml` are
  passed all the same, CodeFlow names each review it keeps and why, and
  deletes none of them. `codeflow present clear` still removes what you
  select.
