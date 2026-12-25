### Changed

<!-- codeflow:release-impact minor -->
- **`codeflow reserve` leaves room for other work.** It hands the programs it
  starts a quarter of the processors as their number of jobs, at least one, and
  says so before the start. Give another number with `--jobs`. Go now gets the
  number too, and a smaller one in your environment stays. A program's own
  option, such as `cargo --jobs`, and the settings of `codeflow test` go before
  it.
