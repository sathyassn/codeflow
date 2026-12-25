### Changed

<!-- codeflow:release-impact minor -->
- **The managed GitHub check runs the full test every night, and no longer
  after every merge.** A pull request and a push to `main` or `master` run the
  short tests, the `essential` mode of your test targets. When none of them
  would run in CI, the full test still runs each time. When `codeflow` cannot
  tell which would run, the check fails with the reason. The names of the checks
  stay the same. Look at the nightly run in the Actions tab, because a fault
  that only the long tests find now shows up there.

<!-- codeflow:release-impact patch -->
- **The managed GitHub check passes only after `codeflow test` ran to its end
  and passed.** If your setup script `.codeflow/ci-setup.sh` ends with `exit`,
  the check fails and says so; remove the `exit`. The script now hands only its
  exported variables to the test. An `EXIT` trap in it runs before the test, so
  a trap that stops a service the test needs has to go, and a `umask` or
  `ulimit` it sets does not reach the test.

<!-- codeflow:release-impact minor -->
- **`codeflow test --would-run` names the targets a run would execute, without
  running them.** It ends with exit code 3 when there is none.

<!-- codeflow:release-impact minor -->
- **`codeflow test` warns when a target used more than half its time limit.**
  The line names the target, the measured time and the `timeout_seconds` to
  set. The result of the run and the exit code do not change.

<!-- codeflow:release-impact patch -->
- **Three common rules for tests stand in the shipped rules.** Long tests run
  at night, a time limit is at least twice the longest measured time, and no
  test judges by the stopwatch. The shipped skills and the test settings schema
  now say that a push runs no test. Three documents and four CI templates still
  carry the old wording about pushes or the weekly run; they follow in a later
  version.
