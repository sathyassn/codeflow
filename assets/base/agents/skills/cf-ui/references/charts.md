# Charts

**Check first whether you need a chart.** Show one number as a number, two numbers in a sentence, and names in a list.

| Question | Part | Markup |
|---|---|---|
| How much of all is done? | seven states in one bar | `cfc-prog`, `cfc-stackbar` |
| How many are completed per day? | a big number and small day bars | `cfc-days` |
| How close to a limit? | gauge with a line for the limit | `cfc-gauge` |
| How far, in steps? | steps or cells | `cfc-steps`, `cfc-cells` |
| How many by due date? | date strip | `cfc-strip` |
| Which is larger? | bars from one line, one colour, number at the end | svg or `cfc-stackbar` with one part |
| How likely by day? | the spread with the likely day in the accent | the full skill has a drawn one, `cf-estimate` |
| How does it go? | flow figure | the full skill has a drawn one, `ow-explainer` |

## Rules

- **Every chart has a table twin** in the same `<figure>`: `<details class="cfc-twin"><summary>Show as table</summary>...</details>`. The check refuses a chart without it.
- **Label for screen readers:** `role="img"` and an `aria-label` that says the finding, with its numbers.
- **The numbers of a bar stand in three places:** `--v`, the words at the end of the row, and the table. Change all three; the check compares the bar with the table. The big share and the key are yours to add up.
- **One axis.** Two measures are two charts.
- **Never add numbers of different kinds.** "Merged" and "Completed" stand beside each other. "Completed" counts tasks by the day the work was complete. Say below it how many are not merged yet.
- **Zero is drawn, a gap is not.** A day that could not be read says "not read".
- **Blue means that work goes on.** As a mark: a session, this minute. In the bar: in progress. In the cells: today.
- **Colour:** state colours only for states. Otherwise ink, one grey, and the accent for the one thing the picture is about.
- Numbers stand at the marks. No grid, no legend when the words can stand on the bars.
- Text in an svg is at least 12.5 px **on the phone**. Draw for 360 wide, or use HTML parts, which wrap by themselves.

## The seven states of agreed work

Always in this order, always these words. The sheet colours them by `data-k`.

| `data-k` | Word |
|---|---|
| `done` | Done |
| `merged` | Merged |
| `ready-to-merge` | Ready to merge |
| `needs-review` | Needs review |
| `in-progress` | In progress |
| `to-do` | To do |
| `on-hold` | On hold |

"Ready to merge" needs a recorded approval and a passed full test. Without both, a complete branch is "Needs review".

Each task counts once. Cancelled ones are not in the total; say how many there are. The share is the first two together. "Merged" is the day of the merge, never the day a task was closed.

## A figure of your own

Use the classes the sheet knows inside `<figure class="cfc-fig"><svg>`: `ln` line, `ar` arrow, `hot` the one line in the accent, `nd` box, `ink` filled, `q` quiet text, `on` text on ink, `stop` red line. Boxes for things, diamonds for a question, one direction, at most seven boxes.
