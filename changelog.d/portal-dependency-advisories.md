### Security

<!-- codeflow:release-impact patch -->
- **The docs portal starter takes fixed `domutils` and
  `postcss-selector-parser` releases.** New advisories against `domutils`
  3.2.2 and `postcss-selector-parser` 7.1.6 fail a blocking dependency audit
  in a project with the portal. The starter's `package.json` now overrides
  `domutils` to 4.1.2, `postcss-selector-parser` to 7.1.8 and `css-select` to
  7.0.0. `css-select` moves too because version 6 calls a `domutils` function
  that version 4 no longer exports. `codeflow update` installs both files.
