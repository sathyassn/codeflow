# Domain Checklist 2: Frontend & UX/UI

Load this checklist inside `cf-review` (or `cf-reviewer` in fallback) when
user-facing web, mobile, desktop, CLI-TUI, or interactive UI surfaces,
components, styles, routes, copy, or client state change.

Driver selection, seat-split QA, browser isolation, and teardown mechanics live
in `cf-model-orchestrator/resources/quality/ui-design.md`. This checklist owns
the adversarial UI review interrogation applied on top of those mechanics.

## 4-lens Adversarial Domain-Logic & Break-It Interrogation

Actively try to break the rendered surface across all four lenses before
accepting any UI change:

1. **Domain & reality validity**:
   - Confirm zero synthetic demo chrome, fake counters, hardcoded placeholder
     rows, lorem ipsum, or toy fixtures leak into real product UI.
   - Verify labels, units, counts, timestamps, status badges, and copy match
     actual domain semantics and live backend or runtime state.
   - Flag any visual or verbal cue a plausible user could read as misleading,
     unsafe, alarming, or a false promise (`.codeflow/rules/writing.md`
     "Meaning the reader takes").

2. **State-machine & guard-rail breaking**:
   - Attempt out-of-order, premature, duplicate, double-click/double-submit,
     back/forward navigation, mid-flow page refresh, stale-tab, and forbidden
     state transitions.
   - Verify every illegal transition is blocked fail-closed with clear,
     actionable feedback and leaves neither client state nor persisted state
     corrupted.
   - Verify destructive actions carry explicit safeguards, accurate scope
     descriptions, and no accidental keyboard or double-submit trigger.

3. **Error, empty, scale & recovery edge cases**:
   - **0 items / empty state**: clear orientation and valid next action, no
     broken layout, NaN, or blank void.
   - **Scale (100+ items)**: pagination, virtualization, scroll containers,
     sticky headers, and search/filter stay usable and responsive without
     overflow or runaway rendering.
   - **Long text and awkward inputs**: long names, unbroken URLs/IDs, special
     characters, and localization expansion wrap or truncate cleanly with zero
     clipping, overlap, or obscured controls.
   - **Corrupt, refused, and offline errors**: malformed inputs, 4xx/5xx API
     errors, timeouts, and offline states surface clear recovery paths without
     white-screening or silently dropping user work.
   - **Unsaved changes & undo/recovery**: switching views, closing modals, or
     navigating away with unsaved edits warns or preserves draft state; retry,
     cancel, and undo paths restore a consistent state.

4. **Cross-aspect & cross-view outcome consistency**:
   - Trigger a mutation in one view, modal, drawer, or tab and verify sibling
     views, summary counters, badges, active filters, URL parameters, persisted
     storage, and full page reloads all reflect the exact same outcome.
   - Flag stale client caches, optimistic-update mismatches, or split-brain
     state across components.

## Visual hierarchy, accessibility, and whole-surface proof

- **Design intent and reuse**: check settled `DESIGN_INTENT` (or valid
  `conform` / `N/A`), clear visual hierarchy, and reuse of existing design
  tokens, accessible primitives, and components before accepting one-off
  styling or new abstractions.
- **Responsive and appearance modes**: inspect breakpoints where layout
  composition actually changes (not only narrowest and widest), plus applicable
  light, dark, high-contrast, and reduced-motion modes with zero wrong-mode
  flash.
- **WCAG 2.2 AA accessibility**: verify keyboard-only navigation, visible focus
  order and trap/restore on dialogs, accessible names and roles, landmarks,
  color contrast, and status/error announcements (unless a stricter or
  surface-specific recorded target governs).
- **Whole-surface browser verification**: verify real rendered behavior through
  Playwright or the platform surface driver (clean console and network,
  interactive control coverage, isolated profile/ports). A code-only review or
  static screenshot alone is never whole-surface UI verification; if browser QA
  could not run, disclose that explicitly in `not_verified`.
