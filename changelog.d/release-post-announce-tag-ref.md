### Fixed

<!-- codeflow:release-impact patch -->
- **Published-release verification resolves annotated tags.**
  The post-announce verification workflow read the tag's commit through
  `commits/tags/<tag>`, which GitHub answers with HTTP 422 for an annotated
  tag, so verifying v4.1.0 failed after publication. It now reads
  `commits/refs/tags/<tag>`, which resolves an annotated tag to its commit,
  and the release contract test refuses the short form.
