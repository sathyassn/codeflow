# What changed in the shared files

For everybody who has a copy of `assets/cf-ui.js`, `assets/parts.css` or `assets/settings.js`. Take the files again, do not repair a copy by hand. The check compares each file with `assets/MANIFEST.json`.

## 28 December, draft 5

### `themes/*.json`, `themes.css`, `cf-ui.css`, `parts.css`: the values of version 6.3

- **Clear has one hue.** Ground `canvas` #f4f8fa, text #1c2d34, accent #2a6d89; dark #0f161a, #e1e9ed, #89c8e5. Take the files, copy no value.
- **`--cf-fill`** is the colour of the first button, the chosen frame, a check mark that is on and a bar of use. In Clear it is the accent, in the other themes their ink.
- **`--cf-tone-menu`** is the ground of a menu, a step deeper than the page. **`--cf-tone-here`** with the text `--cf-accent-strong` marks the chosen line in a menu.
- **`--cf-w-name`** 500 is the weight of titles and names, **`--cf-w-label`** 430 that of labels. In a sheet of your own write these two instead of 600 and 500.
- **Shadows** are softer and take the hue of the theme. The ink of the other themes is a little softer, their colours are the same.
- **Space:** 20 px between groups, 8 px inside a card.
- A link in running text has the accent, a bold word the weight of a name. Both give way to any rule of yours.
- In dark, a step not reached and an empty bar have a quiet light tone.
- The first colour of a chart, `fig-cat1`, is the main colour in Clear.
- In a drawn window under 360 px the path in the head gives way, and a chip that is too long ends with three dots.
- No class, attribute or script changed. A page made with draft 4 needs only the new files.

## 27 December, draft 4

### `themes/mulberry.json`, `themes/ember.json`, `themes.css`: light ground closer to white

- The page was drawn beige beside a white card. It is now drawn at 1.05 to 1, with a trace of its hue.
- Mulberry: `canvas` #fcfbf9, `surface-subtle` #faf9f5, `surface` #fdfdfb. Ember: `canvas` #fdfbf9, `surface-subtle` #fbf9f5, `surface` #fefcfa.
- Dark values, Clear, Almanac and Console are the same. No other file changed.

## 25 December, after the review

### `cf-ui.js`: a filter hid groups for good

- **The fault.** `filter()` judged a group by rows that are visible on the screen. A row in a hidden group is not visible, so the group stayed hidden after the filter was taken away.
- **The repair.** A group is judged by the filter result of its rows: `rows.some(r => !r.hidden)`. If you copied `filter()` into code of your own, change this line first.
- **The header follows.** While a filter is on, the count says "1 of 3". Facts with `data-cf-sum="due:overdue"` are counted again, facts without it hide. Without a filter the first words come back.
- **The proof.** `scripts/test_behaviour.py`: filter on, off, other filter on, off, all rows and groups are back, counts right.

### `cf-ui.js`: new

| Attribute | What it does |
|---|---|
| `data-cf-group="id"` with `data-v="epic"` | puts the rows of a list, or the cards of a board, into groups by `data-epic` |
| `data-cf-list` on the box around board and list | one set of filters and one count for both, a task counts once by its `data-id` |
| `data-cf-clear="id"` | takes all filters away, hidden while none is on |
| `data-cf-picked` | how many filters of a menu are on |
| `data-cf-part` | a part without a header that hides when none of its rows is left |
| `data-cf-name` | the word on a menu button follows the choice |

- A filter that is pressed in the markup counts from the start.
- A closed group with a hit opens while the filter is on, and closes again after it.
- After an answer the focus stands on "Change it", after that on the option again.
- An open menu stays inside its window. It moves left when it would be cut.
- Give the row with "Waiting for you" `data-when="open"`. It leaves when the answer is saved.
- Sort by day with `data-cf-sort="day"` and an ISO date in `data-day`. Before, days were sorted by the word.

### `parts.css`

- `--cf-z` is the zoom. The sheet, the bar and the menu use it. The height of the menu is divided by it, so its foot stays in sight.
- `cfc-nav` has a foot, `cfc-nav-f`, for the settings. On a phone the menu shows four places and the settings.
- The columns of a list grow with the text size. On a phone the count of a menu place stands at its icon.
- In a narrow list the priority stays for High and Critical, beside the title.
- New: `cfc-more`, `cfc-about`.

### `check.py`

- New rule `control`: a date block without a filter, a filter without its list, a menu button without a menu and a view that is not on the page are refused. A page with its own script or with `data-cf-live` is not judged by this rule.

## Headings

The same words in the Fleet Hub, in the templates and in the examples:

| Heading | Holds |
|---|---|
| What's new | what happened since the last visit |
| Progress | all agreed work in seven states |
| Completed per day | the two numbers with small day bars |
| Due dates | date blocks and their list |
| Blocked by | what a task or an epic waits for |

## Standard words, 25 December, evening

The states, the priority and the settings have new words. The keys follow the words. Nothing was released with the old ones.

| Old key | New key | Word |
|---|---|---|
| `ready`, `todo` | `to-do` | To do |
| `in-work`, `work`, `doing` | `in-progress` | In progress |
| `held` | `on-hold` | On hold |
| `on-branch`, `branch`, `here` | `needs-review` or `ready-to-merge` | Needs review, Ready to merge |
| `on-main`, `record` | `merged` | Merged |
| `closed` | `done` | Done |
| `late` | `overdue` | Overdue |
| `your-part` | `needs-action` | Needs your action |
| `waits` | `waiting` | Waiting for others |
| `not-known` | `unknown` | Unknown |
| `still` | `inactive` | Inactive |

- The same keys stand in `data-state`, in `data-k` of a bar, in `data-due` and in `st` of the data file.
- `cfc-pri` now shows the priority with `data-v="high"`. Before, it showed P1 or P2. `cfc-imp` is gone.
- `cfc-place` is new and shows the place in the queue, such as #3.
- `data-imp` is gone, `data-pri` holds 4 for critical down to 0 for none.
- `settings.js` writes new values and still reads the old ones, see `references/settings.md`.

## In React

The same faults can be made there. Filter the rows first, then drop the empty groups, and count the header from the filtered rows. The attributes above are for plain pages only.
