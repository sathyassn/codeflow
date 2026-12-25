### Added

<!-- codeflow:release-impact minor -->
- **A new project starts with a changelog.** The first `codeflow init` writes an
  empty `CHANGELOG.md` and a `changelog.d/` folder for notes that wait for the
  next version; a project that already has release notes, or was set up earlier,
  stays as it is. A repository still has one version and one changelog: a version
  and a changelog for each of its parts are not in this release.
