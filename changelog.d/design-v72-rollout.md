### Changed

<!-- codeflow:release-impact patch -->
- **Design Systems v7.2 rollout and `cf-design` boundary.** Clarified that
  `cf-design` governs consuming products while the CodeFlow and Agent Fleet
  house design system governs `cf-present`, `cf-docs-portal`, and surfaces
  built on them. Shipped canonical v7.2 artifacts (`tokens-v7.2.json`,
  `theme-contract-v7.2.json`, `example-project-theme.json`, and
  `validate_theme_and_contrast.py`) across both skills and mirrors, upgraded
  generated Graphite default-look tokens (`border-control`, `fig-line-soft`,
  light `positive`/`warning`/`fig-warn`, and darkest green `accent-strong`
  `#07312e` at 0.128 OKLab against the 0.105 brand-green floor), documented
  required theme keys, file placement, and `--cf-*`/`--af-*` CSS custom
  property mapping, and wired `scripts/test_design_v72.py` into the gate suite.
