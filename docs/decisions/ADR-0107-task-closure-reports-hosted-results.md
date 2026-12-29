---
id: ADR-0107
uid: 6af84766-6c33-4530-b5d5-2004c3f19ddd
title: Task closure reports hosted results
date: 2026-12-27
status: proposed
superseded_by: null
architecture_impact: none
---

# Task closure reports hosted results

## Context

A contributor can see a task merge and its passing check before the task
record is updated. Closing that record still takes a separate edit. CodeFlow
already reads hosted check results for the work board.

## Decision

`codeflow status --closures` reports a task closed when the reviewed work
reached the default branch and the host reports the named test green. CodeFlow
uses the newest attempt and the configured producer when the project names
one. A test at the pull request head counts when that tree matches the merge
tree. A current approving review row, an approval recorded in the task, or a
current approval from the host supplies the reviewer. The output names the
merge, test, and reviewer.

## Consequences

An unavailable host, unclear result, failed test, or stale review leaves
the task open in the report. A reopen or revert voids the earlier result.
Work on an integration line is reported as progress toward closure.
An explicit gap in a `(must)` criterion keeps the task open. The report
lists other criteria that were dropped or left unshown. Readers judge
whether the tests cover the criteria and whether the reviewer is independent.

`codeflow task close` writes records in one run using their existing
acceptance checks. Projects with local tests use that route. The status
report adds no acceptance evidence to a task record.

## Architecture impact

The status command uses the board's host reader and merge index. CI and
validation still apply the existing rules to changes in the task records.
