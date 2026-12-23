# Waiting on and judging PR checks

Read from `pr-evidence.md`, "After opening", when a required check is red or
stuck, or the adopted policy requires hosted checks green before landing.

## The bounded wait

Only where the adopted policy requires hosted checks green before landing,
run `timeout 30m gh pr checks <url> --required --watch --interval 60`.
Use the harness command timeout of 1800 seconds if `timeout` is unavailable.
This is the only polling command: do not add a preliminary poll, a parallel
poll or a background loop. Wait for this command to finish before reporting
readiness; timeout means missing evidence, not a failed product check.
Never run `--watch` without the ceiling.

If remote protection marks no check required, `--required` fails with
`no required checks reported`. An empty list is not readiness. In that case
only, replace the watch with `timeout 30m gh pr checks <url> --watch
--interval 60`, within the original thirty-minute budget. Match the returned
runs to the project gates. A gate with no readable matching run is missing
evidence.

## Red or stuck checks

Decide each one by "When a check fails or an issue turns up" in
`.codeflow/rules/workflow-discipline.md`. What this page adds:

- Read the log with `gh run view <run-id> --log-failed`, and run the check
  locally where you can. Do not wait for the operator to name the job.
- A fix goes back to its owner (skill step 1); one that changes the accepted
  contract goes back to `cf-plan`.
- Report an unfinished job as missing evidence with the reason the tool gave.
