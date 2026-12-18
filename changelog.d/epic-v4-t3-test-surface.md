### Added

<!-- codeflow:release-impact minor -->
- **Test surface gap reporting (`codeflow test surface`) and `cf-test` skill.**
  Added the `codeflow test surface` subcommand (with opt-in `--strict` mode) to
  scan staged, unstaged, and untracked paths, classify changed surfaces, and
  report missing test classes as JSON without running the gate. Shipped the
  `cf-test` skill across the managed scaffold and mirrors with guidance for
  fail-before/pass-after regression receipts, surface-to-test mapping,
  mock/fake fidelity checks, and local vs. CI verification boundaries.
