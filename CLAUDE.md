<!-- codeflow:managed:begin scaffold=4.2.0 -->
@AGENTS.md

## Routing gate

Invoke `/cf-model-orchestrator` (the Skill tool) before you inspect. The
"Route by touched paths" rule decides which briefs need preflight and
independent discovery. Use `/cf-plan` and `/cf-develop` within the routed or solo flow. Skip it only for conversation or one obvious local check; when unsure, route.

## Claude-specific notes

- Apply the forge-account comparison in AGENTS.md before relying on independent approval or merge evidence.

- Use the native routes in `.claude/skills/cf-model-orchestrator/resources/routing/transport.md`, including the official Codex plugin.
  Read `.claude/skills/cf-model-orchestrator/resources/current-ensemble.json` before launch. Read `.claude/skills/cf-method/references/autonomy.md` for what to settle yourself and what to escalate.
- Before dispatch or review, open "Claude execution" in
  `.claude/skills/cf-method/references/workflow-lifecycle.md` for bounded fan-out
  and the unattended pipeline.

- `.claude/settings.json` wires orient, summary, git-guard and exec-guard.
  Git is hook-enforced. Fix refusals at the cause.
- Before changing the fail-closed sandbox or retrying permissions, read
  "Claude settings" in `.codeflow/rules/git-rules.md`. One harness's settings do not configure another.
<!-- codeflow:managed:end -->
