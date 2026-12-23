# CodeFlow design system reference kit

This folder holds the CodeFlow design system as working files. Open either
reference page from this folder and the whole system works with no build step:
three skins, light and dark, the Display panel, the panels, search, the figures
and the present Comment flow. Both products consume generated files from the same modular token source.

## Scope and ownership

This kit is the CodeFlow and Agent Fleet house design system. It governs
`cf-present`, `cf-docs-portal` and every surface built on them. Agent Fleet
carries the same system in its `agent-fleet-design` skill, so a change to
tokens or visual grammar is made and landed in both repositories together.
It is not `cf-design`: that skill designs a consuming project's own product,
and this kit is never that product's design authority.

## Files

| File | What it is |
|---|---|
| `source/colour.json` | Theme palettes and curated accent bases |
| `source/type.json` | Typefaces, sizes and line heights |
| `source/space.json` | Spacing scale |
| `source/radius.json` | Corner radii |
| `source/elevation.json` | Surface shadows |
| `source/motion.json` | Durations and easing |
| `source/layout.json` | Fixed layout dimensions and media breakpoints |
| `source/geometry.json` | Count-chart geometry |
| `source/floors.json` | Contrast, separation and minimum-mark floors |
| `source/matrices.json` | Full-severity colour-deficiency simulation matrices |
| `source/stages.json` | Stage-to-figure role mapping |
| `source/named-colours.json` | CSS colour names rejected by the authored-style lint |
| `tokens-v7.2.json` | Canonical Design Systems v7.2 token table, contrast pairs, brand-distance data and optional house themes |
| `theme-contract-v7.2.json` | Custom theme contract for CodeFlow and Agent Fleet surfaces (overridable roles, fixed invariants and schema rules) |
| `example-project-theme.json` | Worked project theme example ("Heather") validated against `theme-contract-v7.2.json` |
| `validate_theme_and_contrast.py` | Zero-dependency Python 3 validator for v7.2 contrast floors, darkest-green brand distance and custom theme files |
| `tokens.json` | Generated resolved palettes for six theme/mode pairs |
| `tokens.ts` | Generated typed values and display choices |
| `counts.reference.html` | Shared bar and ring renderer at one task in three hundred |
| `tokens.css` | Custom properties only: type, shape and motion on `:root`, the `data-cf-typeface` and `data-cf-scale` blocks, and six `[data-cf-skin][data-cf-theme]` blocks holding the `tokens.json` values plus `--cf-shadow` and `--cf-fig-na-alpha` |
| `chrome.css` | The `cf-` primitives: header, panels, sheets, grip, rows, pills, popover, dialog, tabs, table of contents, crumbs, provenance, preview card, footer cards, marker, float, composer, rail, toast. Tokens only, no literal colour |
| `figure.css` | Figure frame, legend, caption, table twin and the mark classes of the figure grammar. Colours and faces from `--cf-fig-*` tokens only; sizes and one transition also read `--cf-ui-scale` and `--cf-dur-select`, each with a fallback |
| `chrome.js` | The runtime: prepaint, Display panel, search dialog, panels with collapse, peek and resize, tabs, table of contents, preview card, footer cards, the Comment state machine and the toast. Reads optional page data from `#cf-data` and leaves three seams to the product: search, routing and review delivery. Plain ES2020, no framework |
| `portal.reference.html` | The docs portal shell around one full guide page, six figures across the three altitudes |
| `present.reference.html` | A present session reviewing one figure, Comment mode included |

## How a product consumes it

```
source/*.json -> generator -> CSS, JSON and typed values -> both products
figure.css  -- byte for byte --> product figure sheet
chrome.css  -- behaviour and look reference --> product chrome (Preact, Starlight, or other)
chrome.js   -- behaviour reference --> product runtime
```

- The generator adapts selectors for each consumer. Colour roles carry the
  same value in the same theme, mode and accent. Shared type, layout, elevation
  and motion modules also produce each consumer's sheet.
- `figure.css` is carried byte for byte. A figure drawn for one product renders
  the same in every product that carries the sheet.
- `chrome.css` and `chrome.js` are the reference for what the chrome looks
  like and how it behaves. They are not a drop-in: a product reimplements the
  same primitives, states, motion and keyboard contract in its own stack and
  checks itself against these pages.

## Design Systems v7.2 look and custom theme contract

Design Systems v7.2 lifts the weak contrast and spacing points of the CodeFlow
v4.0.0 Graphite look while keeping that look as the shared default across
CodeFlow (`cf-present`, `cf-docs-portal`, work boards) and Agent Fleet
(`agent-fleet-design`, Fleet Hub). It does not cover `cf-design`, which designs
a consuming project's own product.

### v7.2 look guarantees

| Area | v7.2 rule | Value / floor |
|---|---|---|
| Contrast floors | Text 4.5:1; marks (control edges, graphics, chart lines) and large text 3.0:1 (WCAG 2.x) | 0 of 3,480 checks below floor across the vendored `tokens-v7.2.json` table (0 of 266 default contract pairs, 0 of 22 added pairs, 0 of 3,192 optional-theme checks) |
| Control edges and soft figure lines | Separate control-edge role (`border-control`) and lifted soft figure line (`fig-line-soft`) | `#848484` light, `#737373` dark (3.16:1+ on all five grounds); `border-strong` stays `#c4c4c4` light / `#474747` dark |
| Status inks (light) | Darkened green and amber inks for 4.5:1 text contrast on all grounds and washes | `positive` and `fig-pass` `#227848`; `warning` and `fig-warn` `#8c5c00` |
| Darkest green brand distance | `accent-strong` in light mode clears all five product brand colours by OKLab distance | `#07312e` (0.128 OKLab from nearest brand colour, floor `0.105` OKLab plus `0.015` clear margin; main accent `#12766e` stays declared in-band) |
| Opening / hero spacing (v7.2 reference page) | Compact top padding and top-aligned grid; two columns only when wide enough (`1200px` default, `1320px` optional theme) and figure groups side by side from `690px` (`760px` optional theme) | `padding-top: clamp(28px, calc(2 * var(--vw)), 36px)`, `align-items: start` (~70 px from header to headline at 1920 px); v7.2 reference-page rule, not yet wired into `cf-present` or `cf-docs-portal` runtime chrome |
| Settings gear (v7.2 reference page) | One gear in the header holding page width, theme/look and interface zoom | Reference-page capability (not yet wired into `cf-present` or `cf-docs-portal` runtime chrome, which currently expose Graphite/Slate/Sage, Compact/Default/Large, Light/Dark/System, and Font): Width `centered`, `full` (default `full`); Theme `light`, `dark`, `auto` (default `auto`) plus default look and four optional house themes (Trellis Evolved, Mineral, Meridian, Foundry); Zoom `90`, `100` (default), `110`, `125`, `150` percent |

### Custom theme contract (`theme-contract-v7.2.json`)

| Contract dimension | Rule | Exact keys / floor |
|---|---|---|
| Required theme JSON keys | Every custom theme file must provide all six top-level keys and no unknown top-level keys | `schema` (`"design-systems-project-theme/1"`), `name`, `kind` (`"project"` or `"fleet"`), `contract` (`"theme-contract-v7.2.json"`), `light`, `dark` |
| Optional theme JSON keys | Allowed top-level keys beyond the six required keys | `typefaces`, `radii`, `notes` |
| Overridable colour roles | 46 colour roles in six-digit lowercase sRGB hex (`#rrggbb`); strict parity between `light` and `dark`; unset roles inherit `tokens-v7.2.json` default look | `surface-subtle`, `canvas`, `surface`, `surface-raised`, `surface-overlay`, `text`, `text-muted`, `border`, `border-strong`, `border-control`, `accent`, `accent-strong`, `accent-ink`, `accent-soft`, `on-accent`, `focus`, `accent-vivid`, `on-vivid`, `signature`, `signature-vivid`, `positive`, `positive-soft`, `warning`, `warning-soft`, `danger`, `danger-soft`, `info`, `info-soft`, `plum`, `plum-soft`, `highlight`, `fig-line`, `fig-line-mid`, `fig-line-soft`, `fig-fill`, `fig-hatch`, `fig-accent`, `fig-accent-soft`, `fig-pass`, `fig-warn`, `fig-warn-soft`, `fig-stop`, `fig-cat1`, `fig-cat1-soft`, `fig-cat2`, `fig-cat2-soft` |
| Overridable typefaces | CSS font-family list ending in a generic family (`serif`, `sans-serif`, `monospace`, `system-ui`, `ui-serif`, `ui-sans-serif`, `ui-monospace`); family only | `font-display`, `font-sans`, `font-mono` |
| Overridable corner radii | Pixel values from `0px` to `24px` inclusive | `radius-chip`, `radius-ctl`, `radius-card`, `radius-panel` |
| Brand-green OKLab distance floor | Every chromatic colour set by a `fleet` theme must stay at or above the floor from all five product brand colours; `project` themes are reported against the same floor | `0.105` OKLab distance floor (plus `0.015` clear margin on the default look's darkest green `#07312e`) |
| Fixed invariants (fail closed) | None of `fixed_token_names` in `theme-contract-v7.2.json` may appear anywhere in a custom theme file | Contrast floors (4.5:1 text / 3.0:1 marks and large text across all 144 pairs per mode), layout geometry (`--cf-column-max`, `--cf-measure`, `--page-pad`, `--bar-max`, `--hdr-h`, hero rules, breakpoints, width/zoom options), type scale (`fs-*`, `lh-*`, `fw-*`, `ls-*`, `ws-*`, `12.5px` type floor), spacing rhythm (`pad-card`, `gap-section`, `gap-block`, `rule-w`, `card-top-w`, `stage-edge-w`, `col-inset`, `col-gap`) |

### Custom theme file placement and CSS custom-property mapping

**Where custom theme files live (v7.2 reference contract vs. current v1 loader seams):**

Do not point `primitive_tokens` in `.codeflow/present/config.toml` or
`<portal-dir>/portal.config.json` at a `theme-contract-v7.2.json` file: both
current v1 loaders enforce their strict v1 schemas and fail closed on v7.2
keys. Keep the v7.2 reference-contract theme file separate from the v1
`primitive_tokens` files below.

| Seam / owner | File location | How the surface loads or validates it |
|---|---|---|
| Consuming project (`kind: "project"`), v7.2 reference contract (`theme-contract-v7.2.json`) | Committed repository-relative file such as `codeflow-theme.json` or `.codeflow/codeflow-theme.json` | Validated with `python3 validate_theme_and_contrast.py --theme <path>` and mapped to `--cf-*` CSS custom properties (table below); not loaded by the v1 `primitive_tokens` seams |
| Agent Fleet (`kind: "fleet"`), v7.2 reference contract (`theme-contract-v7.2.json`) | Fleet-owned committed theme file (for example `design/fleet-theme.json` in the Agent Fleet repository) governing `agent-fleet-design` outputs and Fleet Hub | Loaded by the Agent Fleet theme build/runtime into `--af-*` (and `--cf-*` aliases where shared kit sheets load) and gated by `python3 validate_theme_and_contrast.py --theme <path>` (enforcing the `0.105` OKLab brand-green floor) |
| Consuming project, `cf-present` v1 runtime seam (`UtilityTokens`) | Committed repository-relative file such as `.codeflow/present/primitive-tokens.json` (`schema_version: 1` matching `.codeflow/schemas/present/utility-tokens-v1.schema.json`: optional `colors`, `typography`, `spacing`, `radius`, `identity`) | `.codeflow/present/config.toml` points `[primitive_tokens] path = "..."` at the v1 `UtilityTokens` JSON file (`deny_unknown_fields`; rejects v7.2 contract files) |
| Consuming project, `cf-docs-portal` v1 build seam | Committed repository-relative file such as `<portal-dir>/primitive-tokens.json` (exact keys `schema_version: 1`, `light: {"accent": "#rrggbb"}`, `dark: {"accent": "#rrggbb"}`) | `<portal-dir>/portal.config.json` sets `"primitive_tokens": "<repo-relative-path>"` (strict v1 accent parser; rejects any other keys, including v7.2 contract files) |

**How theme JSON keys map to CSS custom properties at runtime and build time:**

| Theme JSON key | CodeFlow CSS variable (`cf-present`, `cf-docs-portal`, work boards) | Agent Fleet CSS variable (`agent-fleet-design`, Fleet Hub) | Selector / emission scope |
|---|---|---|---|
| `light.<role>` (46 colour roles) | `--cf-<role>` (for example `--cf-accent`, `--cf-accent-strong`, `--cf-border-control`, `--cf-fig-accent`) | `--af-<role>` (and `--cf-<role>` alias where shared kit sheets load) | Kit: `[data-cf-theme="light"]`; `cf-present` runtime: `:root[data-cf-theme][data-cf-mode-resolved="light"]`; `cf-docs-portal` build CSS: `:root, :root[data-cfp-skin]` (with `--sl-color-accent: var(--cf-accent)`) |
| `dark.<role>` (46 colour roles) | `--cf-<role>` | `--af-<role>` (and `--cf-<role>` alias where shared kit sheets load) | Kit: `[data-cf-theme="dark"]`; `cf-present` runtime: `:root[data-cf-theme][data-cf-mode-resolved="dark"]`; `cf-docs-portal` build CSS: `:root[data-theme="dark"], :root[data-theme="dark"][data-cfp-skin]` |
| `typefaces["font-display"]`, `typefaces["font-sans"]`, `typefaces["font-mono"]` | `--cf-font-display`, `--cf-font-sans`, `--cf-font-mono` | `--af-font-display`, `--af-font-sans`, `--af-font-mono` | `:root` (family list only; type scale sizes, line heights, weights and tracking remain fixed) |
| `radii["radius-chip"]`, `radii["radius-ctl"]`, `radii["radius-card"]`, `radii["radius-panel"]` | `--cf-radius-chip`, `--cf-radius-ctl`, `--cf-radius-card`, `--cf-radius-panel` | `--af-radius-chip`, `--af-radius-ctl`, `--af-radius-card`, `--af-radius-panel` | `:root` (clamped to `0px` through `24px`) |

Unset keys inherit the v7.2 default look from `tokens-v7.2.json`. Fixed tokens
(`fixed_token_names`) are never emitted from a theme file. Validate any custom
theme before use:

```sh
python3 validate_theme_and_contrast.py
python3 validate_theme_and_contrast.py --theme example-project-theme.json
```

## Naming and persistence contract

| Surface | Names |
|---|---|
| Root attributes | `data-cf-skin` (`graphite`, `slate`, `sage`), `data-cf-theme` (`light`, `dark`), `data-cf-accent` (`green`, `plum`, `violet`, curated per theme), `data-cf-typeface` (`archivo`, `inter`, `plex`), `data-cf-scale` (`compact`, `default`, `large`) |
| State attributes, set by the runtime and never stored themselves | `data-cf-nav` and `data-cf-toc` (`collapsed`, restored from `cf.nav.open` and `cf.toc.open`), `data-cf-preload` (set until the view has mounted and painted), `data-cf-mounted` (on the mounted view), `data-cf-comment` (`armed`) |
| `localStorage` keys | `cf.skin`, `cf.accent`, `cf.theme` (`light`, `dark`, `system`), `cf.typeface`, `cf.scale`, `cf.nav.width` (220 to 360), `cf.nav.open`, `cf.toc.open`, `cf.nav.groups` (JSON of collapsed groups) |
| Custom properties | `--cf-<role>` for chrome, `--cf-fig-<name>` for figures |
| Chrome classes | `cf-` prefix throughout, for example `cf-header`, `cf-panel`, `cf-row`, `cf-pill`, `cf-marker` |
| Figure classes | `cf-fig` and `cf-fig-*` for the frame, `cf-legend` and `cf-key`, `cf-fig-title` and `cf-fig-details`, `cf-m-<mark>` for every mark of the grammar (`cf-m-layer--remote` for layer-remote) and part classes such as `cf-m-cap` and `cf-m-trans-head`, `cf-f-*` for axes, rules, ticks and hit areas, `cf-t` for table twin text, and `data-cf-tone` (`accent`, `cat1`, `cat2`) on a toned mark group and its key |
| Ids and hooks | `cf-main`, `cf-nav`, `cf-toc`, `cf-data` (page data JSON), `cf-present-document`; page hooks: every `data-cf-*` attribute `chrome.js` queries, among them `data-cf-view`, `data-cf-open`, `data-cf-toggle`, `data-cf-sheet`, `data-cf-peek`, `data-cf-section`, `data-cf-document`, `data-cf-block-id`, `data-cf-anchor` and `data-cf-tool`; the reference pages show each one in place |
| Runtime surface | `window.CF` with `CF.view`, `CF.mount(el)`, `CF.getPref(name)`, `CF.setPref(name, value)` and `CF.toast(msg)`; the `cf:prefs` event fires on every Display change and when the system scheme changes under `system` |

The theme preference `system` is stored, never written to the root: the root
always carries the resolved `light` or `dark`. The prepaint block at the top of
`chrome.js` applies every stored choice except `cf.nav.groups` before first
paint; the runtime applies the groups when the view mounts. A product inlines
the prepaint block in `<head>`.

## Drift checks a consumer can run

| Check | How |
|---|---|
| Roles equal per role | Read `tokens.json` and the added values in `tokens.css`; for each pair and role, the product sheet's `--cf-<role>` value is identical |
| Figure sheet unchanged | `cmp` of `figure.css` against the product copy prints nothing |
| No literal colour in chrome or figure rules | The colour grep below prints nothing; named colours are not caught by the grep |
| No em or en dash in any kit file | The dash sweep below prints nothing |
| Pages stand alone | Every `href` and `src` in the reference pages is an in-page `#` link or names a file in this folder; no remote URL anywhere in the kit |
| Rendered checklist | Open both pages in every skin and mode at 1280 and 375: no console error, no horizontal scroll at 375, narrow figure variants under a 646 px container, reduced motion honoured, and every control working: the Display pills with the choice remembered, search by click, `/` and Ctrl or Cmd K, nav groups, panel collapse, peek by hover, keyboard, `[` and `]`, the resize grip within 220 to 360, the altitude tabs, the table of contents, the preview card, the footer cards, and on the present page the topbar, the section route and the Comment flow from `C` through gestures, composer, markers, rail, verdict and submit, with Escape closing at each step |

```
cmp figure.css ../path/to/product/figure.css
grep -nEi '#[0-9a-f]{3,8}\b|\b(rgba?|hsla?|hwb|lab|lch|oklab|oklch|color)\(' chrome.css figure.css
perl -CSD -ne 'print "$ARGV\n" if /\x{2013}|\x{2014}/' *
```

## Writing rules

Every string on a page follows these rules; the copy guide
(`cf-editorial-review/references/copy-guide.md`) states them in full:

- Visuals first: a lead sentence above each figure, the acting sentences below.
- Short plain sentences; bullets or a table where they carry facts better
  than prose.
- No em or en dash; use a comma, colon, full stop or hyphen.
- Titles name the subject in words, never a bare identifier.
- Sentence case, except the uppercase mono kicker.
- No slogans, no "not X but Y" turns, no rhetorical triplets.

## Where the doctrine lives

The rules this kit renders are in the same skill folder, one level up in
`resources/`: `utility-presentation-system.md` (the separation of planes, the
composition rule and the altitude grammar) and `figure-grammar.md` (the nine
families, twelve rules, altitude contract, mark vocabulary and figure
declaration). Read them before authoring a page or a figure; read this kit to
see them run.

## Updating tokens

Edit the modules in `source/`, then run `node source/generate.ts` from this
kit directory. In the CodeFlow repository, run `node scripts/design-tokens-sync.ts`
from the repository root to update consumers, mirrors and managed baselines.
Use `--check` to reject drift without writing. The present asset build runs
this check and rejects palette floors and authored style literals.

Run `node --test source/*.test.ts` for planted palette/literal failures and
geometry checks. `node source/measure.ts` reports every worst pair.
Fixed layout tokens resolve to literals in generated sheets to keep bundle size
within its existing budget; semantic theme properties remain dynamic.

The opt-in count renderer in `count-charts.js` is consumed by
`counts.reference.html`. It allocates at least the token minimum to positive
counts, retains exact count labels and rejects impossible allocations. It does
not add a new present document block type. Serve the kit with a local static
server for this ES-module example.

The `length-*` entries in the layout module are a resolved-literal table,
not semantic design tokens. Generation substitutes their values to avoid
repeating long custom-property names within the current asset budget. Shared
spacing and breakpoint roles will replace recurring entries when the bar or
navigation work next edits these sheets. Value-named colour properties are
forbidden; authored colours must use semantic roles.
