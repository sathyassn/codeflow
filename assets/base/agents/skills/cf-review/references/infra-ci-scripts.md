# Domain Checklist 4: Infra / CI / Scripts

Load this checklist inside `cf-review` (or `cf-reviewer` in fallback) when CI/CD
workflows, containers, IaC, release pipelines, hooks, or automation scripts
change.

## Least privilege and trust boundaries

- Verify minimal workflow and cloud permissions: explicit narrow
  `permissions:` blocks, scoped tokens, least-privilege IAM roles, and no
  wildcard write-all grants.
- Check untrusted PR and fork safety: flag workflows that check out or execute
  untrusted PR head code inside privileged contexts (`pull_request_target`,
  `workflow_run`, secrets-bearing jobs) or interpolate untrusted PR/branch
  metadata directly into shell commands.
- Confirm deployment, release, tag, and protected-branch boundaries still
  require explicit human authority and cannot be bypassed by automation.

## Secret hygiene

- Confirm secrets never appear in command-line arguments, stdout/stderr logs,
  `set -x` shell traces, build artifacts, container image layers, cached
  files, or exported job outputs.
- Verify temporary credential files or rendered configs use restrictive
  permissions and are cleaned up on both success and failure exits.
- Confirm secret-bearing steps do not run on untrusted inputs without an
  explicit trust boundary.

## Supply-chain and artifact pinning

- Verify third-party CI actions are pinned to immutable full commit SHAs (not
  mutable major/branch tags), container base images are pinned by digest where
  policy requires, and downloaded binaries verify cryptographic checksums or
  signatures.
- Inspect added or bumped build tools, package registries, and install scripts
  for unpinned remote execution (`curl | sh`) or unverified sources.

## Fail-closed execution

- Require strict error handling (`set -euo pipefail` in POSIX/bash scripts or
  the language's strict error-propagation equivalent) and explicit quoting of
  variables and paths containing spaces or glob characters.
- Flag swallowed failures (`|| true`, ignored exit codes, empty catch blocks)
  that let a failing check report green.
- Confirm CI gates treat pending, cancelled, missing, stale, or zero-test
  runs as non-passing; a skipped heavy job counts only when backed by an
  explicit verified reuse rule.

## Rollback, checkpointing, and resource bounds

- Verify stateful scripts and infrastructure changes are idempotent on rerun
  and define a clear rollback or checkpoint recovery path on partial failure.
- Confirm explicit timeouts, CI concurrency limits, retry caps, and bounded
  disk, memory, and parallelism so a hung or runaway job cannot starve runners
  or shared hosts.
- Verify teardown hooks release temporary directories, background processes,
  containers, ports, locks, and worktrees cleanly without destroying unrelated
  state.
