### Fixed

<!-- codeflow:release-impact patch -->
- **The docs portal builds in a Windows folder opened by its short name.** It no
  longer refuses the project's own files as uncommitted when the project is
  opened through a name such as `MYPROJ~1`.
