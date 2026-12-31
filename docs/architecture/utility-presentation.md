# Utility presentation system

<!-- HOW layer. Graduated area page for the utility presentation system.
     Sources: ADR-0048, ADR-0049, ADR-0053, ADR-0063, ADR-0068. The normative
     authoring doctrine is the shared skill resource and the figure grammar
     beside it; this page records the system's structure and contracts. -->

## Concept

**One design system carries every utility surface CodeFlow renders.** Agents
author the subject and the runtime owns the chrome, so the same tokens,
altitude and figure grammar apply to a bounded review session and to a durable
repository guide.

It is not the design system of a product that consumes CodeFlow.
That product's design direction belongs to `cf-design`, which never governs
these surfaces.

This system is the CodeFlow and Agent Fleet house design system. Agent Fleet
carries the same tokens and visual grammar in its `agent-fleet-design` skill,
so a change to either is made and landed in both repositories together.

The two surfaces differ only in job.

- The portal is a guide to the project as it stands: a composed visual
  presentation of the sources with supporting text, never the Markdown
  re-rendered. It points to decisions and work records as folders.
- A present session is a composed review document, never a chat answer
  restyled.

## Architecture

- The doctrine is two files, copied into both skills by parity rather than by
  reference.
- The token values are one contract held equal across both stylesheets.
- Two tests keep the copies honest.
- The surface-specific contracts live in each skill's own reference, so a
  change to one surface's gate never edits the shared file.
- Graphite, Slate and Sage are the kit skins. Archivo, Inter and IBM Plex Sans
  are independent font choices. An unset font is Inter on both surfaces.

## Technical

The runtime controls first, then the contracts and what verifies each one.

| Display control | Values | How it applies |
|---|---|---|
| Font | Archivo, Inter, IBM Plex Sans; the Palette row below selects the skin separately | root data attributes read before first paint, on both surfaces |
| Size | Compact 0.94, Default 1.00, Large 1.12 | the type floors below are never crossed |
| Palette | Graphite, Slate, Sage | each pill carries a canvas swatch and an accent swatch read from the live custom properties of the skin it selects, so the control shows the three families rather than naming them |
| Appearance | Light, Dark, System | set through the same root data attributes on both surfaces |

`codeflow present export --theme` accepts Graphite, Slate and Sage as lowercase values.

Older theme names still resolve.

- `instrument` and `technical` resolve to Graphite, `editorial` to Slate and
  `ink` to Sage. In the portal, `signal` resolves to Graphite and `folio` to
  Sage.
- Saved skin choices use the same mapping. Saved font choices `instrument` and
  `editorial` become Archivo and Inter. Explicit font choices are kept.
- Export keeps its `editorial` default, which resolves to Slate.

| Contract | Where | Verified by |
|---|---|---|
| Shared doctrine text | `assets/base/agents/skills/{cf-present,cf-docs-portal}/resources/utility-presentation-system.md` | scaffold parity tests; `codeflow doctor --check managed-drift` |
| Figure grammar | `assets/base/agents/skills/{cf-present,cf-docs-portal}/resources/figure-grammar.md`: nine families, twelve rules, altitude contract, mark vocabulary, declaration field reference; `figure-grammar-specimens.md` beside it: one specimen per family, loaded when authoring a figure (decision record ADR-0068) | scaffold parity tests; the families table and the evidence-board pointer pinned in `crates/codeflow-core/tests/manifest_consistency.rs` |
| Figure declaration | the schema in ADR-0068 as updated on 2026-09-24; the field reference is `figure-grammar.md` section 6 | the grammar module `docs-portal/scripts/figure-grammar.mjs` and its figure gate (`npm run browser:verify`, present `npm run check:figures`); `codeflow validate --portal` re-derives each fact and rebuilds each companion |
| Figure thresholds | text floor 12.5 px (token sheet); mark floor 9 px on the inner mark, narrow break 646 px, elongation ceiling 1.5, clearance 8 px and collision depth 1 px (grammar module); per-figure elongation ceiling with reason (portal configuration) | declared once by the project; the figure gate reads them |
| Portal carriers | `docs-portal/scripts/lib.mjs` (`cf-stage` parser, altitude trio tablist, full-width `text` fences, tables, media) | adapter tests; `npm run browser:verify` |
| Present blocks | `crates/codeflow-present` document schema under `.codeflow/schemas/present/` | present contract tests |
| Type floors | micro 12.5 · caption 13 · ui 13.5 · body 15 px; measure 68ch; scales 0.94 / 1.00 / 1.12 | `utility-tokens.css` and `styles.css` values; token contract test |
| Token equality | 27 kit roles × Graphite/Slate/Sage × light/dark, plus three typeface stacks and the mono stack | `portal_utility_tokens_match_present_skins` in `crates/codeflow-core/tests/manifest_consistency.rs` |
| Design Systems v7.2 tokens and theme contract | `assets/base/agents/skills/{cf-present,cf-docs-portal}/resources/design-system/{tokens-v7.2.json,theme-contract-v7.2.json,example-project-theme.json,validate_theme_and_contrast.py}`: zero contrast failures (3,480 checks), darkest green `accent-strong` `#07312e` (`>= 0.105` OKLab brand-green floor), `border-control` / `fig-line-soft` (`#848484` light / `#737373` dark), compact opening spacing, single settings gear, required theme JSON keys (`schema`, `name`, `kind`, `contract`, `light`, `dark`), project and fleet file locations, and `--cf-*` / `--af-*` CSS variable mapping | `scripts/test_design_v72.py`, `validate_theme_and_contrast.py`, and `crates/codeflow-core/tests/design_kit.rs` |
| Page classes | explanatory: the altitude trio with a family figure in every panel and in every how-to section, chosen by the altitude contract; illustrated; pass-through with a named reason; derived lookup, generated from a closed set of derivations; records are folders, not portal pages (ADR-0064) | `codeflow validate --portal`; portal composition gate |
| Precedence | shared resource is normative; ADR-0053's design-intent note is historical evidence | ADR-0063 |

Three carriers are not promised:

- Mermaid and any other diagram syntax on both surfaces. The portal renders a
  Mermaid fence as plain code.
- A present `diagram` block, which present refuses.
- A hierarchy tree in the portal, where a structure figure carries it.

Adding one requires an adapter or runtime change and an ADR.

- The family figure is the default form (ADR-0068) and a rendered carrier on
  both surfaces.
- A portal page binds a declaration in `portal.config.json`, and the adapter
  draws it as a companion beside the unchanged source. Raw HTML in a source
  stays escaped, so a figure enters a page only through its declaration.
- A present document carries the declaration in a `figure` block, which the
  client draws with the same grammar module.

### Terminal signs and colour

Human-facing CLI commands (`status`, `work next`, `orient`, `doctor`, `test`, `validate`, `ci`, `pr preflight`, `ids check`, `policy show`, `follow list`, `feedback list`, `remote protect`, `integrate`, `init`, `update`, `estimate outcomes`, `report ceremony`) render state words and verdicts using the shared `cf-ui` terminal signs and `ansi16` colours from `ui/look/terminal.json` and `ui/look/states.json`.

- **Colour terminal:** when the target stream (stdout or stderr independently) is a TTY and `NO_COLOR` is unset or empty, each fixed contract sign is drawn in Unicode with its contract `ansi16` colour beside its word. Counts of `0` omit colour so zero counts never look like a fault.
- **No colour or pipe:** when `NO_COLOR` is set to a non-empty value or the stream is piped or redirected, each sign falls back to its plain ASCII form beside its word and zero `0x1b` escape bytes are emitted. When the plain sign matches the word ignoring case (such as `done` / `Done`), the word is printed once (`Done`).
- **Unchanged machine and hook surfaces:** `--json`, Markdown (`--md`, `follow snapshot`, `feedback list --write`), record files, exit codes, and agent hook/guard responses (`codeflow hook ...`, `codeflow git-hook ...`) emit no terminal signs or ANSI escapes.
- **Untrusted text:** branch names, record titles, paths, and remote text are always escaped under the TSK-388 terminal sink rules before any styled token is assembled.
