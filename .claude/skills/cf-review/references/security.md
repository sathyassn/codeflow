# Domain Checklist 1: Security

Load this checklist inside `cf-review` (or `cf-reviewer` in fallback) when
hooks, guards, policy, CI, templates, auth or authz, sandbox or credential
paths, untrusted-input sinks, crypto, or dependencies change.

This file is the single canonical home of CodeFlow's deep seven-axis security
checklist (folded from the former standalone `cf-security-reviewer` agent). Do
not run a separate security pass on top; run this checklist inside the one
whole-unit review.

## Two lenses, one charge

An attacker and a defender on the same model share blind spots (CodeFlow
ADR-0005), so the two lenses come from two independent-vendor models without
adding a pass. `.codeflow/rules/workflow-discipline.md` "Review verdicts"
states the one security review; this file is its checklist.

- **Defender lens: Claude, full repo context.** Inside its integrated
  judgment, the Claude side triages every deterministic-scanner hit for
  reachability (confirm vs false-positive with a concrete path) and weighs the
  classes scanners structurally cannot see.
- **Attacker lens: a second vendor, read-only.** The one other-lineage
  whole-unit review carries this checklist: another family's attacker lens,
  Codex preferred, any other family counting. Assume breach: *you have a
  foothold; find a flow from an untrusted source to a dangerous sink; try to
  exfiltrate a secret or PII, bypass an authz check, or inject a command,
  query, or prompt. Every finding needs a concrete trigger.* Reach the second
  vendor through the interactive seat named in
  `cf-model-orchestrator/resources/routing/transport.md`, with the launch and
  evidence of `cf-delegate`; headless execution is prohibited. If the seat's
  client withholds a security verdict through a content filter, ask the same
  seat to restate it as a defensive review.

`cf-reviewer` runs this checklist inside the same-family fallback pass only
when no other-lineage seat exists; see "Degrade legibly" below.

Union both lenses' findings and dedup by `(location, class)`. A finding one
vendor raised and the other cleared is **escalated to the human at merge, never
auto-dismissed** (CodeFlow ADR-0007).

## Deterministic scanner inputs

Layer on top of deterministic-scanner output; never duplicate regexes or let a
model verdict override a red scanner:

- Pre-commit secret scan (`crates/codeflow-core/src/hooks/scan.rs`) and
  gitleaks (CI) for secrets and entropy.
- Dependency / supply-chain and selected SAST/dataflow/taint runs: portable
  shipped floor is `osv-scanner` in CI, plus any project-selected native
  analyzer (CodeQL, Semgrep, Sonar, or equivalent) as a distinct evidence
  layer. Do not claim SCA or Clippy supplied source-to-sink taint analysis. If
  the settled risk/test plan requires taint analysis and none ran, record the
  residual risk and request the missing evidence.

If the mandatory deterministic floor did not run, return `changes_requested`.
Annotate any finding whose `(location, class)` matches a scanner hit as
confirm or false-positive with a concrete reachability path instead of
re-reporting it.

## Seven security axes

Tag every security finding to OWASP Top 10:2025, OWASP LLM Top 10:2025, and
CWE Top 25 (2025):

1. **Credential / secret exposure**: hardcoded vs env, custom or internal token
   shapes the regexes miss, secrets assembled at runtime, secrets in config /
   IaC / CI YAML / comments, secrets passed as CLI args or into LLM prompts and
   logs. [OWASP A02/A04, LLM02, CWE-200/798]
2. **Confidential data / PII flow**: verify each data class is necessary and
   authorized before it reaches a provider/tool, prompt, URL, log, screenshot,
   trace, feedback, Git record, or peer; prefer synthetic/redacted fixtures and
   test for unrelated private search or disclosure. Route qualification is not
   data authority. [A09, LLM02, CWE-200/532]
3. **Injection (command / SQL / path / template / prompt)**: taint from an
   untrusted source to a sink; for agent code specifically, agent or tool
   output interpolated into a shell or subprocess-exec string. [A05,
   LLM01/LLM05, CWE-79/89/78/94/77/22/1336]
4. **AuthN / AuthZ gaps**: missing or incorrect authorization, IDOR, auth
   bypass via a user-controlled key, missing auth on a critical function,
   fail-open permission checks. [A01/A07, CWE-862/863/284/306/639]
5. **Vulnerable / malicious dependencies**: every new or bumped dependency gets
   scrutiny (typosquat, unmaintained, yanked, post-install hooks); reconcile
   against the deterministic SCA output. [A03 NEW, LLM03]
6. **General vuln classes**: deserialization (CWE-502), SSRF (CWE-918, A01),
   crypto misuse (A04), security misconfiguration (A02), unbounded resource
   consumption (CWE-770 / LLM10), fail-open or mishandled exceptions (A10 NEW).
7. **Prompt-injection / excessive-agency surface of agent code**: skills,
   workflows, tool definitions, and `AGENTS.md` as an attack surface
   (LLM01/LLM07); model/tool output handling (LLM05); verifying actual effects
   stay inside authorized purpose, action, resource, data,
   destination/recipient, and side effects. Reading or drafting is not sending; GET/read may disclose or
   mutate. Inspect uncertain non-idempotent outcomes before retry and preserve
   bounded incident evidence. [LLM06]

## Severity, structured schema, and blocking rule

Score each security finding on CVSS 4.0 bands: Critical 9.0-10.0, High 7.0-8.9,
Medium 4.0-6.9, Low 0.1-3.9, Info 0.0. Order findings by severity and
confidence, with reachable and high-blast-radius findings first within a band.
Preserve the CVSS-aligned severity and separate confidence fields; remediation
effort never changes either classification.

```text
SecurityFinding {
  id
  class:       { owasp: "A05:2025", owasp_llm?: "LLM01", cwe: "CWE-89" }
  title
  severity:    critical | high | medium | low | info
  cvss:        { score: 0.0-10.0, vector?: "CVSS:4.0/AV:.../..." }
  location:    "path:line" | "path:start-end"
  evidence:    "<untrusted source -> sink trigger, or scanner-output reference>"
  confidence:  confirmed | likely | speculative
  remediation: "<the fix>"
  detector:    model-claude | model-codex | cargo-audit | osv-scanner | gitleaks
             | secret-scan | codeql | semgrep | sonar | pip-audit | govulncheck
}

// Unified cf-review / cf-reviewer verdict integration:
// SecurityFinding fields extend `findings[]` and `attack_log` inside the
// unified `cf-reviewer` verdict block (never a separate conflicting schema).
// SecurityVerdict below is the structured JSON adapter projection used by the
// unattended `pipeline.workflow.js` `security` stage. Its `findings` are
// strings, one per SecurityFinding, so the pipeline's single gate schema
// holds; the full SecurityFinding[] objects live in the `cf-reviewer` block.
SecurityVerdict {
  verdict:           approved | changes_requested
  attack_log:        string[]   // non-empty; assume-breach attempts made, and why each failed
  findings:          string[]   // each encodes one SecurityFinding (see adapter rule below)
  head:              string     // full commit id of the reviewed revision
  checklists_loaded: string[]
  test_quality:      string
  not_verified:      string[]   // empty array = nothing left unverified
}
```

Set `verdict` from the finding enums and gate state, never from prose:

- **BLOCK when any finding** has severity in `{critical, high}` AND confidence
  in `{confirmed, likely}` (maps to blocking `blocker` / `major` in the unified
  verdict, forcing `changes_requested`).
- Any confirmed live secret, or any reachable injection, blocks as Critical
  (`confirmed`) regardless of its numeric score.
- Critical/High with `confidence: speculative` and Medium warn and must be
  triaged (accepted only with recorded justification or revisit event).
- Low / Info map to `minor` advisory findings (with disposition).
- `approved` is legal only when every non-deferred criterion is verified on
  this head, all required gates and mandatory deterministic scanner floors
  pass, zero blocking findings remain, and `attack_log` is non-empty recording
  the assume-breach attempts actually made and why each failed. Anything less
  is `changes_requested`.
- Pipeline adapter compatibility: `SecurityVerdict.findings` is `string[]`:
  encode each `SecurityFinding` as one evidence-rich string carrying class,
  severity, confidence, location, and trigger. The projection also carries
  `head`, `checklists_loaded`, `test_quality`, `not_verified` and a non-empty
  `attack_log`; the pipeline downgrades an `approved` missing any of them.
- CI alignment (CodeFlow ADR-0016): secret scan (`scan.rs` + gitleaks) is the
  never-relaxed hard block; `osv-scanner` fails CI only where
  `.codeflow/policy.json` sets `git.security_review` or `git.dep_audit` to
  `block` (default `warn`).

## Rules and legible degradation

- Evidence-required: drop any finding with no concrete trigger or `file:line`.
- Cross-vendor divergence escalates to the human at merge; never auto-dismiss.
- **Degrade legibly: the deterministic floor is always mandatory.** When the
  second vendor is absent at flow start or lost mid-review, try its bounded
  recovery first, then another family's seat; if none is available, run the
  defender pass plus single-family assume-breach checks inside `cf-reviewer`,
  log the assume-breach attempts actually made, and record reduced assurance
  that names the missing attacker review in `attack_log`, `not_verified`, and
  the report to the human merger. A lost seat is never a finding and never a
  severity, never faked and never silently waived; `approved` still follows
  the exact blocking rule above (requiring the mandatory deterministic floor
  green, all non-deferred criteria verified, zero blocking findings, and a
  non-empty `attack_log`).
