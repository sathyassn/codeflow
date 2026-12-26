---
name: cf-test
description: Choose and run tests for changed behavior, record a failing and passing probe, and check for gaps before review. Use during implementation or when auditing test evidence.
---

# Test changed behavior

## Fail-before / pass-after receipt

For a bug fix or behavior change, write a regression test or repeatable probe
before changing the implementation. Run it on the old behavior. Require the
expected failure and check its cause. A broken fixture or a build error does
not reproduce the defect. Fix the setup and rerun if necessary.

After the change, repeat the same command with the same inputs and require a
pass. Record both observations in the task or review evidence. Include the
revision, exact command, exit code and relevant output for each run. Use
disposable data and keep secrets out of commands and output.

| Run | Example command | Observed result |
|---|---|---|
| Before | `cargo test --test flags rejects_duplicate` | Exit 101, duplicate option accepted |
| After | `cargo test --test flags rejects_duplicate` | Exit 0, one test passed |

## Map the change to tests

Run `codeflow test surface` before committing. Shadow mode reports changed
paths and missing test classes as JSON and exits 0 on gaps. Opt in with
`codeflow test surface --strict` to exit 1 on gaps. Exit 2 means the check
could not complete. The report uses names in the working tree, including
staged and untracked changes. It cannot see committed changes, unchanged
tests, or what assertions prove.

Read the whole diff against the task base. Include callers and downstream
effects even when the report misses them. For each affected row, name the
test and observed result in every column. Flag uncovered surfaces and list
missing cases, including any boundary exercised only by a fake.

| Changed surface | Unit | Integration or contract | Adversarial probe |
|---|---|---|---|
| API/contracts | Validate fields | Round-trip a real client request | Send a malformed payload |
| Persistence/state | Check transitions | Write, reopen and read | Interrupt a write and retry |
| Auth/policy | Check each decision | Exercise the enforcement point | Try a denied operation and verify no side effect |
| CLI/flags | Parse options | Check output and exit status of the binary | Combine conflicting flags |
| Config/migrations | Check defaults | Upgrade an old fixture and reload | Reject invalid input without partial writes |
| UI/flows | Check state updates | Complete the flow in a browser | Retry after an interrupted submission |

## Check mock and fake fidelity

Flag mock-only or stub-only evidence for persistence, write order,
normalization or concurrency. Exercise the real implementation with a
disposable store or filesystem. Reopen persisted data, inspect ordering
after an injected failure, compare normalized values across a round trip,
or coordinate competing writers and assert the final state. Compare any
fake with the same contract. Report the remaining gap if the real boundary
is unavailable.

## Decide where to run each check

| Where | Checks |
|---|---|
| Local | Capture the fail-before and pass-after receipt, run targeted tests and probes, inspect the surface report and run `codeflow test --mode quick` before review. |
| Hosted CI | Run the short tests on a pull request and after a merge. Run long tests, the full matrix and multi-OS checks at night, unless the project requires them on the candidate. Check the results for that revision. |
| Both | Run applicable lint, schema and contract checks locally and in CI. |

When tests run long, set a time limit or work on a slow machine, follow
`.codeflow/rules/workflow-discipline.md` "Tests and time".

Keep local proof even when CI is green. Leave matrix replication to CI and
honor the project's separate landing and release checks. Report failures,
skips and unverified cases explicitly. A surface report never runs tests.
