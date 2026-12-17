# Domain Checklist 3: Backend / API / Data

Load this checklist inside `cf-review` (or `cf-reviewer` in fallback) when API
endpoints, RPC/IPC/CLI contracts, schemas, migrations, queries, storage,
tenancy or row-level security (RLS), background jobs, identifier handling,
state mappings, cache behavior, or concurrency/transaction paths change.

For performance-, scale-, or concurrency-sensitive paths, apply
`cf-model-orchestrator/resources/quality/performance.md` alongside this
checklist and require measured or stress/race evidence when the claim or risk
is material.

## Boundary contracts and runtime validation

- Verify every external and runtime input (HTTP, RPC, CLI flags/stdin, files,
  webhooks, queue messages, env vars) is parsed and validated at the boundary
  despite static types.
- Check explicit handling of invalid, absent, null, empty, oversized,
  wrong-type, and unexpected fields; reject silent coercion, broad escape
  types, or unchecked type-check bypasses with concrete risk.
- Confirm wire/schema/CLI compatibility: flag undeclared breaking changes to
  request/response shapes, exit codes, status codes, error envelopes, or
  pagination/sort contracts.
- Confirm pagination, query limits, and payload sizes are bounded so untrusted
  callers cannot trigger unbounded reads or memory exhaustion.

## AuthN, AuthZ, tenancy, and RLS zero leakage

- Verify authentication and object-level / action-level authorization on every
  read, write, list, search, batch, export, webhook, and background worker
  entry point (check for IDOR and missing checks on secondary endpoints).
- Verify multi-tenant isolation and row-level security (RLS): every query,
  cache key, index lookup, file path, and job payload enforces tenant scope
  from verified identity, never from user-controlled IDs alone.
- Confirm zero cross-tenant leakage through error messages, existence checks,
  counts, pagination totals, logs, or elevated service-role/admin bypass paths.
- Verify fail-closed defaults when credentials, roles, tenant context, or
  policy lookups are missing or error out.

## Transactions, idempotency, and concurrency

- Inspect transaction boundaries and atomicity: ensure multi-step writes cannot
  leave partial or orphaned state on error, crash, or timeout.
- Check idempotency and retry safety: non-idempotent mutations, webhooks, and
  queue consumers handle duplicate delivery, out-of-order events, and retry
  amplification safely (using idempotency keys or conditional writes where
  applicable).
- Probe concurrency hazards: races, check-then-act (TOCTOU), lost updates,
  stale reads, lock ordering / deadlocks, and shared mutable state across
  threads, async tasks, or parallel workers.
- Inspect schema and data migrations: verify safe rollout/rollback
  (expand-contract where live traffic runs), table-lock impact, backfill
  idempotency, and zero destructive data loss without explicit approval.

## Adversarial failure handling and operational diagnosability

- Probe dependency failures: upstream timeouts, connection pool exhaustion,
  partial batch failures, disk full, corrupt records, and cancelled requests
  must degrade predictably and release resources cleanly.
- Reject swallowed errors, silent empty fallbacks that mask real failures, and
  unbounded retry loops without backoff or jitter.
- Check N+1 query patterns, missing indexes on new lookup paths, and blocking
  I/O inside async executors.
- Verify errors and structured logs give operators enough context (IDs, state,
  boundary, cause) to diagnose incidents without leaking secrets or PII.

## Adversarial checks

- **D5. Identifier and case-normalization consistency.** Verify identifier
  and key handling and case normalization agree across all read, write, lookup,
  and deduplication paths. Trace entity IDs across providers, collections,
  tables, and service boundaries. Compare case folding, trimming, encoding,
  and canonical format on both write and lookup paths. Flag lookups that pass
  a raw ID from one provider against a canonicalized key in another.
  Exercise case variants and normalization collisions.
- **D6. Pre-save staleness and optimistic concurrency.** Verify that writes
  to external stores or shared state reject stale inputs. Check that the
  version check or equivalent concurrency protection holds through the
  mutation so a concurrent change between check and write (TOCTOU) cannot
  cause an overwrite.
- **D7. Unknown enum, status, and context states.** Exercise unknown, unmapped,
  and unexpected values. Verify that they fail closed, without silently
  defaulting to a valid state or falling through to normal processing.

- **D14. Data, cache, and state invariants.** Trace the source of truth from
  mutation through cache keys, invalidation, and subsequent reads. Check
  tenant and version scope, cold and stale caches, retries, concurrent
  readers or writers, and partial failures. Verify cache and durable state
  converge across views and restarts, and that any permitted stale interval
  stays within the contract. Exercise a write followed by a read through
  the affected caller and cache or persistence boundary.
- **Persistence test fidelity.** Inspect state mutations and ordering in test
  fakes, stubs, and mock callbacks. If a real persistence write or ordering step
  in production code were deleted or reordered, would the test fake/callback
  still let the test pass?
