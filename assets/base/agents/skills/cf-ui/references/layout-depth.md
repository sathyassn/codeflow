# Layout, height and corners

## The page

```html
<body class="cfc-page">
  <header class="cfc-bar"> mark, name, place, state ... gear </header>
  <main class="cfc-main"> parts, 40 px apart </main>
</body>
```

- Full width is the default (1320), Narrow is the choice of the reader. Do not centre a narrow column yourself.
- `cfc-stack` puts things below each other, `cfc-row` beside each other, `cfc-cols` in equal columns (`data-cols="3"`, or `wide-side` for a wide and a narrow one, `data-align="start"` when heights differ).
- Parts react to **their own width**, not to the screen. You need no media query. A part in a narrow column stacks by itself.
- An app with places uses `cfc-shell` with `cfc-nav`. The button that collapses it is a round icon button at the top of the menu, the gear stands at its foot. On a phone the menu moves to the bottom and shows four places.

## Seven heights

| Height | For | Markup |
|---|---|---|
| In | holds things or takes text | `cfc-column`, `cfc-input` |
| Ground | the page | body |
| Flat | history, evidence, what is OK | `data-level="flat"` |
| Card | what matters now | `cfc-card` |
| Up | what needs the hand of the reader. **One on a page.** | `data-level="up"` |
| Float | menu, settings, notice | `cfc-menu`, `cfc-notice` |
| Block | a dialog that must be answered | `cfc-dialog` |

- Work on hold is dashed: `data-level="on-hold"`.
- No raised card in a raised card. Inside a card use space or a hairline.
- Never a coloured line at the edge of a card. State is a mark with its word.
- In the dark, higher is lighter. The sheet does it.
- In a terminal height is: space, a frame, a reverse line.

## Corners

Inside = outside minus the gap, as long as the gap is 8 px or less.

| Part | Clear | Role |
|---|---|---|
| Button, field, segments | 12 at 36 px high | `--cf-radius-ctl` |
| Chosen segment | 9 | `--cf-radius-seg` |
| Icon alone | full circle, 36 px, 44 on touch | `--cf-radius-round` |
| Chip, filter, count | full | `--cf-radius-pill` |
| Card | 18 | `--cf-radius-card` |
| Card in a column | 14 | `--cf-radius-incard` |
| Panel, dialog, window, column | 22 | `--cf-radius-panel`, `--cf-radius-well` |
| Menu, line in it | 14, 9 | `--cf-radius-menu`, `--cf-radius-item` |

Each theme has its own values in `.codeflow/ui/look/radius.json`. Use the roles, never a number. The focus ring takes the shape of the thing: never give it a radius.
