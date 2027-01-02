<!-- codeflow:managed:begin scaffold=4.4.1 -->
@AGENTS.md

## Claude-specific notes

- `/cf-model-orchestrator` (the Skill tool) comes before inspection, research or edits on the work its row in AGENTS.md names, decided by the paths a change touches, and when unsure too. Use `/cf-plan` and `/cf-develop` within the routed or solo flow.
- Apply the forge-account comparison in AGENTS.md before relying on independent approval or merge evidence.
- `.claude/settings.json` wires orient, summary, git-guard and exec-guard. Git is hook-enforced.
- Use the fail-closed sandbox: outside it a slip reaches the whole machine. Before you change it or any permission, or retry a failed sandboxed command or a refused permission, read "Claude settings" in `.codeflow/rules/git-rules.md`. One harness's settings do not configure another.
- Use the native routes in `.claude/skills/cf-model-orchestrator/resources/routing/transport.md`, including the official Codex plugin. Read `.claude/skills/cf-model-orchestrator/resources/current-ensemble.json` before launch.
- What to settle yourself and what to escalate: `.claude/skills/cf-method/references/autonomy.md`.
- Before dispatch or review, open "Claude execution" in `.claude/skills/cf-method/references/workflow-lifecycle.md` for bounded fan-out and the unattended pipeline.
<!-- codeflow:managed:end -->
