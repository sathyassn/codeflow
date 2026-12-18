# Domain Checklist 5: Docs & Artifacts

Load this checklist inside `cf-review` (or `cf-reviewer` in fallback) when
documentation, ADRs, specs, READMEs, runbooks, changelog notes, task or epic
records, or generated artifacts change.

Where substantial prose changes structure, voice, credibility, or audience fit,
apply `cf-editorial-review` in this same review pass. Plain-writing and
meaning-taken rules live once in `.codeflow/rules/writing.md`.

## Concept-first structure

- Confirm documents open with the outcome, mental model, and who uses them
  before diving into mechanics, flags, or exhaustive tables.
- Verify the document matches its altitude: guides explain how concepts fit,
  ADRs record decisions and trade-offs, runbooks give verified operational
  steps, and task records state bounded outcomes and acceptance evidence.

## DRY single source of truth

- Flag copy-pasted rules, command tables, schemas, counts, or checklists that
  duplicate an existing canonical source and will drift over time.
- Prefer one canonical home with direct links or pointers over restated copies
  across skills, READMEs, ADRs, and portals.

## Verified links, paths, symbols, and numbers

- Verify every file path, relative link, anchor, CLI command, flag, config
  key, identifier, count, and version cited in the diff against the actual
  repository at this revision.
- Flag broken links, renamed files, outdated defaults, unrun example commands,
  and numbers copied from chat or an earlier commit without live verification.

## Cold-reader clarity and plain writing

- Read as a cold reader with no chat history: flag undefined internal jargon,
  bare record IDs used as titles without naming the subject in words, missing
  prerequisites, and ambiguous instructions.
- Check `.codeflow/rules/writing.md`: reject mannered prose (slogans, "not X
  but Y" turns, rhetorical triplets, dramatic fragments, stacked hedges, colon
  reveals, walls of text) and em or en dashes in prose.
- Apply "Meaning the reader takes": flag any title, label, message, figure, or
  example a plausible reader could take as wrong, unsafe, alarming, offensive,
  or a false promise as a material finding, not a wording nit.
- Confirm figures follow `.codeflow/rules/writing.md` "Figures by surface"
  (fenced ASCII in Markdown files, records, and PR bodies; portal grammar on
  docs-portal pages).

## Record and release-truth consistency

- Verify the diff updates the truth it makes stale: capabilities, architecture
  docs when an ADR declares impact, frozen specs, task deliverables and
  acceptance criteria, and release/changelog impact fragments.
- Confirm historical records (closed ADRs, frozen specs, prior release notes)
  are not silently rewritten to erase history; record new decisions in new
  entries or explicit superseding links.
- Verify generated artifacts (rendered templates, manifests, portal outputs)
  match their sources with zero uncommitted drift.
