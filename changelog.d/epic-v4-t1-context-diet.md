### Changed

<!-- codeflow:release-impact minor -->
- **Trimmed always-loaded startup context and added tier ceilings.** Reduced
  the combined `CLAUDE.md` and `AGENTS.md` startup templates by more than 40%
  across all three tiers (Full: 20,927 to 12,534 bytes, Standard: 20,780 to
  12,386 bytes, Minimal: 15,613 to 9,027 bytes) by moving bulky procedural
  detail into on-demand references and rendering `.codeflow/rules/` moment
  pointers as bare filenames while preserving all security floors,
  tracked-work ownership and independent-review invariants. Amended ADR-0083
  and added startup byte-ceiling checks in `artifact_budget_contract` so
  shipped startup context stays within each tier budget.
