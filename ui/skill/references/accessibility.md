# Accessibility

- **Keyboard:** every act works with Tab, Enter, Space, Escape. Use real `button`, `a`, `details`, `input`. `[` collapses the sidebar.
- **Focus** is always visible. Never remove the outline.
- **Names:** a control with an icon alone has `aria-label` and the same words in `data-tip`. A field has a `label`.
- **State** is a mark and a word. Read the page in grey: is anything lost?
- **Contrast:** text 4.5 to 1, the edge of a field 3 to 1. The themes are tested. Do not put quiet text on a coloured ground.
- **A finger** gets 44 px. The sheet does it by itself on touch.
- **Text size and zoom** belong to the reader. Never set a font size in `px`; use the classes or `var(--cf-fs-1)` to `var(--cf-fs-8)`.
- **Phone, 390 wide:** nothing scrolls sideways but a table, a terminal, a change and the columns of a board, each inside its own frame.
- **Without script** the page still reads: groups open by themselves, views show the first one.
- **Animation:** nothing moves when the reader switches it off or the system asks for less.
- **Paper:** printing is light, without controls. State still reads by its shape and its word.
- **Language:** `<html lang="en">`, one `h1`, no heading level left out. The look comes from the class, not from the level.
- **Live parts:** a value that changes by itself sits in `role="status"`, at most one on a page.
