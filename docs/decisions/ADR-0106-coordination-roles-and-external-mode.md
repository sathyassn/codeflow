---
id: ADR-0106
uid: b63649e4-9aec-4841-82e8-1a22cb0c61a2
title: "Coordination roles and external mode"
date: 2026-12-20
status: proposed          # proposed | accepted | superseded
superseded_by: null       # ADR id, set on supersession; a dated Note may also be appended
architecture_impact: "docs/architecture.md, the coordination state row: roles align to lead, developer, reviewer and operator, and [coord].mode adds standalone (default) and external (all FU ledger writes off) modes; written in EPC-025 (TSK-440)"
---

<!-- ADRs are append-only: written at the moment of decision. Never rewrite
     existing content; you may set superseded_by, or append a clearly-dated
     Note. Warranted at Tier-3 decision
     points only (new dependency, schema change, boundary change), not one
     per task. If architecture_impact is not none, update docs/architecture.md
     in the same PR. -->

# ADR-0106: Coordination roles and external mode

## Context

ADR-0086 and ADR-0094 (together with the 2026-11-03 Worker rename amendment
in EPC-025) designed CodeFlow's clone-local coordination ledger around the
role names `director`, `coordinator`, and `worker` (planning a schema
version 2 rename from `LN-NNN` to `WK-NNN`), and assumed every adopting
project always writes follow-ups (`FU-NNN`) into `.git/codeflow/coord/`.
On 2026-11-25 at 19:29, the owner directed that "CodeFlow v4's coordination
should adopt the same terms, names and formats" across the coordination
ecosystem. On 2026-12-20, the owner further directed that projects can use
CodeFlow standalone without Agent Fleet, and that when CodeFlow is used
with Agent Fleet there must be no conflicting or duplicate tracking
systems. Before `TSK-439` begins the schema version 2 cutover for
`v4.2.0`, the role vocabulary, the exact per-field migration rules, the
helper-tracking path for a lone lead, and the standalone-versus-external
boundary must be settled in one decision.

## Decision

Targeting `v4.2.0` (carried in EPC-025 through `TSK-439`, `TSK-1126`, and
`TSK-440`), CodeFlow aligns its coordination role vocabulary to four roles
and introduces dual-mode `[coord]` configuration in
`.codeflow/project.toml`.

### 1. Aligned roles (`lead`, `developer`, `reviewer`, `operator`)

CodeFlow retires `director`, `coordinator`, and `worker` as canonical v2
role names and retires the unshipped 2026-11-03 rename of `LN-NNN` to
`WK-NNN` (`codeflow worker`, `worker_*` events) before `TSK-439` starts:

- **`lead`** replaces both `director` and `coordinator`. A root lead holds
  a work stream (`WS-NNN`) with no `parent`; a child stream's lead holds a
  stream with a `parent` (`WS-NNN`). Hierarchy stays expressed by
  `Stream.parent`, not by a separate role name.
- **`developer`** replaces `worker` for implementation, build, research,
  and consult lanes (`LN-NNN` with `role: developer`).
- **`reviewer`** names independent review lanes (`LN-NNN` with
  `role: reviewer`), making author-versus-reviewer separation explicit in
  ledger state, session names, and status views.
- **`operator`** remains the human operator acting from an interactive
  terminal. `operator` is never a follow-up holder or handover target;
  `awaiting_operator` remains a condition on a follow-up, never a holder.

The durable lane entity keeps `LN-NNN` and `lane_*` event names, carrying
an explicit v2 `role` field (`developer` or `reviewer`) on `lane_opened`.
Stream lease events move in schema version 2 from `coordinator_claimed`,
`coordinator_adopted`, and `coordinator_released` to `lead_claimed`,
`lead_adopted`, and `lead_released`, alongside `lead_renamed` and
`lead_helpers_updated`. Session names follow `<role>/<id>/<slug>`:
`lead/WS-NNN/<slug>`, `developer/LN-NNN/<slug>`, and
`reviewer/LN-NNN/<slug>` (retiring `director/...`, `coord/...`, and
`worker/...`). The CLI aligns to `codeflow lead` and
`codeflow lane --role developer|reviewer`; legacy `codeflow coordinator`,
`codeflow coord rename|resume`, and legacy role aliases remain accepted
with a deprecation notice and are omitted from help. No new schema
version 2 event is written under a retired role or event name.

### 2. Field-specific schema v1-to-v2 migration rules

Distinct ledger fields hold distinct value domains and MUST NOT share one
flat role enum. Schema version 2 keeps full backwards-compatible replay of
every schema version 1 log (`docs/coordination-ledger.md`) by applying
exact per-field validation and legacy alias folding:

| Field or surface | Schema v1 (shipped) | Schema v2 canonical | v1 replay and legacy alias folding | Explicitly refused |
|---|---|---|---|---|
| `recorded_by.role` and `CODEFLOW_COORD_ROLE` | `coordinator`, `operator`, or lane id `LN-NNN` | `lead`, `operator`, or lane id `LN-NNN` (bound to a lane with `role: developer` or `reviewer`) | v1 `coordinator` (and CLI/env aliases `coordinator`, `director`) folds to `lead`; `LN-NNN` stays `LN-NNN`; `operator` stays `operator` | bare `developer` or `reviewer` without a lane id `LN-NNN` (actor binding requires lane id, seat instance, and generation) |
| `FollowUp.holder` (`item_added.holder`) | `coordinator` or lane id `LN-NNN` | `lead` or lane id `LN-NNN` | v1 `coordinator` (and alias `director`) folds to `lead`; `LN-NNN` stays `LN-NNN` | `operator` (never a holder; use `awaiting_operator`) and bare `developer` or `reviewer` |
| `item_handed_over.to_holder` | `coordinator` or lane id `LN-NNN` | `lead` or lane id `LN-NNN` | v1 `coordinator` (and alias `director`) folds to `lead`; `LN-NNN` stays `LN-NNN` | `operator` (never a handover target) and bare `developer` or `reviewer` |
| `FollowUp.waits_on` (`item_added`, `item_updated`) | `FU-NNN` or `LN-NNN` | `FU-NNN` or `LN-NNN` | `FU-NNN` and `LN-NNN` unchanged | any role name (`lead`, `developer`, `reviewer`, `operator`, `coordinator`, `director`, `worker`) |
| `FollowUp.links` (`Target::Lane`) and `LaneClose.successor` | `LN-NNN` | `LN-NNN` | `LN-NNN` unchanged | any role name or non-`LN-NNN` identifier |
| `FollowUp.source` (immutable) and `source_reference` | `source` in `operator`, `coordinator`, `lane`, `review`, `issue`, `outside`; `source_reference` optional (may carry `LN-NNN`) | `source` in `operator`, `lead`, `developer`, `reviewer`, `issue`, `outside`; `source_reference` optional (accepts source-lane `LN-NNN` and external refs) | v1 `coordinator` (alias `director`) folds to `lead`; v1 `lane` (alias `worker`) folds to `developer`; v1 `review` folds to `reviewer`; `operator`, `issue`, `outside` unchanged; v1 `source: "lane"` and `source_reference: "LN-NNN"` replay cleanly | unknown source tokens; updating `source` through `item_updated` |
| `Lane` (`lane_opened`, `Subject::Lane`) | `LN-NNN` with `stream`, `slug`, `scope` (no `role`) | `LN-NNN` with `role` (`developer` or `reviewer`), `stream`, `slug`, `scope` | v1 `lane_opened` without `role` folds with `role: developer`; `LN-NNN` and `lane_*` events keep their numbers | `lead` or `operator` as lane `role`; writing `WK-NNN` or `worker_*` events |
| Stream lease events (`WS-NNN`) | `coordinator_claimed`, `coordinator_adopted`, `coordinator_released` | `lead_claimed`, `lead_adopted`, `lead_released`, `lead_renamed`, `lead_helpers_updated` | v1 `coordinator_*` replays and folds identically to `lead_*` | writing new v2 events under `coordinator_*` names |
| `item_checked.answer_source` | bounded text (commonly `operator`) | unchanged | unchanged | secret-shaped or unbounded values |

### 3. Lead-only helper path

Subagents and helpers run inside a `developer` or `reviewer` lane remain
recorded under that lane's `seat_attached` attempt and updated via
`lane report`. In addition, a lone `lead` with no open `developer` lane or
attempt records, updates, and closes bounded lead helpers directly on its
stream (`WS-NNN`) through `lead_helpers_updated`
(`codeflow lead helper ...`), folded onto `Stream` and shown under the
stream row in `codeflow coord status --tree`. A lone `lead` is never forced
to open a dummy `developer` lane or file a `lane report` to track bounded
helpers.

### 4. Dual-mode `[coord]` configuration (`standalone` vs `external`)

`.codeflow/project.toml` defines an optional `[coord]` section, overridden
when set by the `CODEFLOW_COORD_MODE` environment variable:

```toml
[coord]
mode = "standalone" # "standalone" (default) | "external"
```

Missing `[coord]` or missing `mode` defaults to `"standalone"`. Any value
other than `"standalone"` or `"external"` fails closed with a diagnostic
naming both valid values.

- **`standalone` (default):** The clone-local coordination ledger
  (`.git/codeflow/coord/`, `FU-NNN`, `LN-NNN`, `WS-NNN`), its CLI
  commands, and its session/turn-end surfaces work as before with the
  aligned role names (`lead`, `developer`, `reviewer`, `operator`).
  Projects can use CodeFlow standalone with no Agent Fleet dependency.
- **`external` (with Agent Fleet):** **Every local `FU` ledger write and
  mutation is OFF.** CodeFlow appends no `item_*` follow-up events,
  refuses non-item commands or events that mutate local `FU` state
  (specifically `codeflow lane hand-over` / `lane_handed_over`, which
  reassigns open follow-ups held by a lane across streams in
  `crates/codeflow-core/src/coord/transition.rs:844-869`), maintains **no**
  read-only duplicate copy or mirror of Agent Fleet items in
  `.git/codeflow/coord/`, and writes no local follow-up heartbeat or
  tracking state. Mutating `codeflow follow` write commands (`add`,
  `update`, `check`, `hand-over`, `close`, `drop`, `reopen`, `purge`) and
  `codeflow lane hand-over` (`lane_handed_over`) fail closed (exit 1) with
  an explicit diagnostic stating that `[coord].mode = "external"` delegates
  coordination tracking to the external system (Agent Fleet) and disables
  all local `FU` ledger writes and mutations. When a clone switches from
  `standalone` to `external` with an already-populated
  `.git/codeflow/coord/` ledger, every disabled command refuses without
  modifying `events.jsonl`, `counters.json`, or existing folded `FU` state.
  Read-only surfaces (`codeflow hook session-orient`,
  `codeflow coord status`, and the turn-end check) report external mode
  cleanly without creating or modifying `.git/codeflow/coord/` and without
  emitting overdue or unlogged-follow-up warnings (including for any
  pre-existing standalone `FU` items). Only one authoritative coordination
  record exists (in Agent Fleet), while CodeFlow continues to own
  repository-local work records (`EPC-NNN`, `TSK-NNN`, `ADR-NNN`,
  `SPC-NNN`), PR contracts, git guards, policy, and test/CI gates.

This amends ADR-0086 and ADR-0094 on role names, schema version 2 event
and field migration, lead-only helper tracking, and dual-mode ledger
activation. The non-control boundary of the coordination ledger, its
cooperative-binding semantics, the git floor, and independent cross-family
review (ADR-0077, ADR-0086, ADR-0094) remain unchanged.

## Consequences

Easier:

- Standalone CodeFlow and Agent Fleet share one role vocabulary (`lead`,
  `developer`, `reviewer`, `operator`), removing translation friction
  between `director`/`coordinator`/`worker` and external orchestration.
- Independent review lanes are explicitly typed (`role: reviewer`) beside
  `developer` lanes on the existing `LN-NNN` entity without breaking
  schema version 1 logs or `counters.json`.
- A lone `lead` records and updates bounded helpers directly on its stream
  without inventing a `developer` attempt.
- Projects using Agent Fleet keep one authoritative coordination tracker
  with zero duplicate or conflicting local `FU` ledgers, while standalone
  projects keep the full local coordination ledger by default.

Harder:

- Schema version 2 validation and replay must enforce per-field rules
  rather than one shared enum and must fold legacy v1 values
  (`coordinator`, `lane`, `review`, `coordinator_*`) deterministically.
- Every follow-up write command, non-item `FU`-mutating command
  (`codeflow lane hand-over` / `lane_handed_over`), status view, and hook
  surface must check effective `[coord].mode` (`.codeflow/project.toml`
  plus `CODEFLOW_COORD_MODE`) before writing or warning, and must be tested
  on both a fresh repository and an already-populated standalone ledger.

Ruled out:

- Shipping `director`, `coordinator`, or `worker` / `WK-NNN` / `worker_*`
  as canonical v2 ledger roles, entity ids, or event names.
- Allowing `operator` in `FollowUp.holder` or `item_handed_over.to_holder`,
  or allowing role names in `FollowUp.waits_on`, `Target::Lane`, or
  `LaneClose.successor`.
- Writing a read-only duplicate copy or shadow mirror of Agent Fleet items
  into `.git/codeflow/coord/` in `external` mode.
- Requiring a lone `lead` to fabricate a `developer` attempt or
  `lane report` to record lead helpers.

## Architecture impact

`docs/architecture.md`, the coordination state row: roles align to `lead`,
`developer`, `reviewer`, and `operator`, and `[coord].mode` adds
`standalone` (default) and `external` (all `FU` ledger writes off) modes;
written in EPC-025 (`TSK-440`).
