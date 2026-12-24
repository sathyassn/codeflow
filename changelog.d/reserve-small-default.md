### Changed

<!-- codeflow:release-impact minor -->
- **`codeflow reserve` leaves room for other work.** A command uses a quarter
  of the processors, at least one, and says the number before it starts. Ask for
  another number with `--jobs`. The limit now also reaches Go, and a smaller
  number in your environment stays.
