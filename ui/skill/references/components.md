# Parts

Copy the markup, change the words. Do not add classes of your own and do not style a part again. All of them at once: `examples/parts.html`.

## Surfaces and structure

### Card

`cfc-card`. Things that belong together.

`data-level`: up, flat, held. `data-pad` for inner space. Head: `cfc-card-h`.

```html
<section class="cfc-card"><div class="cfc-card-h"><h3>Failed checks</h3><span class="cfc-count">2</span></div>...</section>
```

### Group that collapses

`cfc-fold`. Any group. Give it an `id` and it remembers its state.

Open, closed. `data-quiet` for one without a card.

```html
<details class="cfc-fold" id="app" open><summary><b>Ferry app</b><span class="cfc-count">3</span><span class="cfc-fold-sum"><span><b>1</b> overdue</span></span></summary>...</details>
```

### Several groups

`cfc-folds`. Three groups or more.

The button says "Collapse all" or "Expand all" by itself.

```html
<div class="cfc-folds"><div class="cfc-row"><span><span class="cfc-quiet">By project</span></span><button type="button" class="cfc-btn" data-variant="quiet" data-size="s" data-cf-foldall>Collapse all</button></div>...</div>
```

### List

`cfc-list`, `cfc-item`. Like things, one a line.

```html
<ul class="cfc-list"><li class="cfc-item"><i class="cfc-mark" data-state="overdue" role="img" aria-label="Overdue"></i><span class="cfc-grow"><b>Read the winter timetable</b><small>FER-310</small></span><span class="cfc-date" data-due="overdue"><i class="cfc-mark" data-state="overdue" aria-hidden="true"></i>2 days overdue</span></li>
</ul>
```

### Facts

`cfc-facts`. Name and value.

```html
<dl class="cfc-facts"><dt>To undo</dt><dd>one week</dd></dl>
```

### Empty, error, no right

`cfc-empty`. Nothing to show: why, and the next step.

See template `state`.

```html
<div class="cfc-empty"><b>Your fleet is empty</b><p>Add one repository.</p><button type="button" class="cfc-btn" data-variant="primary">Add a repository</button></div>
```

### Notice

`cfc-notice`. Something the reader should know about the page itself.

Offline, old version, update.

```html
<div class="cfc-notice" role="status"><i class="cfc-icon" data-icon="wifi-off" aria-hidden="true"></i><div class="cfc-grow"><b>No connection since 12:41</b></div></div>
```

### Table

`cfc-tbl` in `cfc-scroll`. Comparison, reference, twin of a chart. Not for lists of work.

`data-num` for numbers.

```html
<div class="cfc-scroll"><table class="cfc-tbl"><thead><tr><th scope="col">Name</th><th scope="col">Default</th></tr>
</thead><tbody><tr><th scope="row">--test</th><td>off</td></tr>
</tbody></table>
</div>
```

## Words and marks

### Short points

`cfc-points`. Up to three facts, 14 words each.

First child a mark or icon, then words, then chips.

```html
<ul class="cfc-points"><li><i class="cfc-mark" data-state="running" role="img" aria-label="Running"></i><span>One session builds the payment</span><span class="cfc-row" data-gap="s"><span class="cfc-date" data-due="later">until 5 Jan</span></span></li>
</ul>
```

### Status, waiting for, upcoming

`cfc-say`. How something stands.

At most three points for each.

```html
<dl class="cfc-say"><dt>Status</dt><dd><ul class="cfc-points"><li><i class="cfc-mark" data-state="running" role="img" aria-label="Running"></i><span>One session builds the payment</span></li>
</ul>
</dd></dl>
```

### State

`cfc-st`. Mark and word in a row.

18 states, see `marks-words.md`.

```html
<span class="cfc-st"><i class="cfc-mark" data-state="running" aria-hidden="true"></i>Running</span>
```

### Chip

`cfc-chip`. State or tag on a surface.

`data-state`, or `data-line` for a plain tag.

```html
<span class="cfc-chip" data-state="overdue"><i class="cfc-mark" data-state="overdue" aria-hidden="true"></i>2 days overdue</span><span class="cfc-chip" data-line>Recommended</span>
```

### Count

`cfc-count`. How many in a group.

`data-state="needs-you"` only for open questions.

```html
<span class="cfc-count">12</span>
```

### Date

`cfc-date`. When it is due.

Overdue, today, soon, later, none.

```html
<span class="cfc-date" data-due="soon">in 3 days</span>
```

### Priority, place in the queue

`cfc-pri`, `cfc-place`. How much a task matters, and its place in line.

Critical, high, normal, low, none; `#1`.

```html
<span class="cfc-pri" data-v="high" title="Priority: high">High</span><span class="cfc-place" title="Place in the queue: 1">#1</span>
```

### Assignee or lead

`cfc-who`. Who has it.

The title carries the full name.

```html
<span class="cfc-who" title="Lead of the Ferry site">SL</span>
```

### Source of a statement

`cfc-basis`. Beside a state, a note, a cause or an estimate.

`data-basis`: verified, reported, unknown. Verified and unknown name the source and the time, reported names who and when. In a narrow place only the mark and the word, the rest in `title`.

```html
<span class="cfc-basis" data-basis="verified"><i class="cfc-mark" data-basis="verified" aria-hidden="true"></i><b>Verified</b> own Git, 12:54</span><span class="cfc-basis" data-basis="reported"><i class="cfc-mark" data-basis="reported" aria-hidden="true"></i><b>Reported</b> Ferry app lead, 11:20</span><span class="cfc-basis" data-basis="unknown"><i class="cfc-mark" data-state="unknown" aria-hidden="true"></i><b>Unknown</b> GitHub, last read 09:10</span>
```

### Age of a number

`cfc-fresh`. Beside what was read.

`data-old` when the read failed.

```html
<span class="cfc-fresh"><i class="cfc-icon" data-icon="refresh-cw" aria-hidden="true"></i>own Git 12:54</span><span class="cfc-fresh" data-old><i class="cfc-mark" data-state="at-risk" aria-hidden="true"></i>old, GitHub as of 09:10</span>
```

## Controls

### Button

`cfc-btn`. An act.

`data-variant`: primary (one a view), danger, quiet. `data-size="s"` in a row. Not possible: `aria-disabled="true"` and say why beside it.

```html
<button type="button" class="cfc-btn" data-variant="primary">Try again</button>
```

### Icon button

`cfc-ib`. An act everybody knows.

Quiet, primary, `data-size="s"`. Always `aria-label` and `data-tip`.

```html
<button type="button" class="cfc-ib" aria-label="Search" data-tip="Search  /"><i class="cfc-icon" data-icon="search" aria-hidden="true"></i></button>
```

### One of a few

`cfc-seg`. Two to five views of the same thing.

`data-cf-view="id"` shows the part with the same `data-in`.

```html
<span class="cfc-seg" role="group" aria-label="Group by" data-cf-view="progress"><button type="button" data-v="project" aria-pressed="true">Project</button><button type="button" data-v="epic" aria-pressed="false">Epic</button></span>
```

### Filter

`cfc-filter`. Narrow a list. Several add up inside one type, and narrow between types.

Rows carry `data-cf-row` and `data-<by>`; the count follows in `data-cf-count="id"`, the counts in the headers of the groups follow too.

```html
<button type="button" class="cfc-filter" data-cf-filter="tasks" data-by="due" data-v="overdue" aria-pressed="false"><i class="cfc-mark" data-state="overdue" aria-hidden="true"></i>Overdue <i>2</i></button>
```

### Group by

`cfc-pop` with `data-cf-group`. Puts the rows of a list into other groups, or the cards of a board into other columns.

Each button names the list and the fact: `data-cf-group="tasks-l"` and `data-v="epic"` read `data-epic` from the rows. `data-names` gives words and order to the values. The list says its own way in `data-group`. Number keys, such as the priority, run from high to low. A fact in a header with `data-cf-sum="due:overdue"` is counted again.

```html
<details class="cfc-pop"><summary class="cfc-btn"><span class="cfc-quiet">Group by</span><span data-cf-name>Project</span><i class="cfc-icon" data-icon="chevron-down" aria-hidden="true"></i></summary><div class="cfc-menu" role="group" aria-label="Group by"><button type="button" data-cf-group="tasks-l" data-v="project" data-names='{}' aria-pressed="true">Project</button><button type="button" data-cf-group="tasks-l" data-v="pri" data-names='{"4":"Critical","3":"High"}' aria-pressed="false">Priority</button></div></details>
```

### Priority filter

`cfc-pop` with `data-cf-filter`. Critical, High, Normal, Low, No priority.

Rows carry `data-pri`, 4 for critical down to 0 for none. The button shows how many are chosen. A value without a task stays in this menu and gets `data-zero`. In every other filter it is left out.

```html
<details class="cfc-pop"><summary class="cfc-btn"><span>Priority</span><span class="cfc-count" data-cf-picked hidden>0</span><i class="cfc-icon" data-icon="chevron-down" aria-hidden="true"></i></summary><div class="cfc-menu" role="group" aria-label="Priority"><button type="button" data-cf-filter="tasks" data-by="pri" data-v="4" aria-pressed="false"><span class="cfc-grow"><span class="cfc-pri" data-v="critical" title="Priority: critical">Critical</span></span><span class="cfc-quiet cfc-num">2</span></button><button type="button" data-cf-filter="tasks" data-by="pri" data-v="3" aria-pressed="false"><span class="cfc-grow"><span class="cfc-pri" data-v="high" title="Priority: high">High</span></span><span class="cfc-quiet cfc-num">1</span></button></div></details>
```

### Clear filters

`data-cf-clear`. Takes every filter away. Hidden while none is on.

Beside the filters, with the empty state `data-cf-none`.

```html
<button type="button" class="cfc-btn" data-variant="quiet" data-size="s" data-cf-clear="tasks" hidden>Clear filters</button>
```

### Small menu

`cfc-pop`. A choice of many, or several at once.

Closes on Escape and beside it.

```html
<details class="cfc-pop"><summary class="cfc-btn"><span>Assignee</span><i class="cfc-icon" data-icon="chevron-down" aria-hidden="true"></i></summary><div class="cfc-menu" role="group" aria-label="Assignee"><button type="button" data-cf-filter="tasks" data-by="who" data-v="quay-dev" aria-pressed="false"><span class="cfc-who" title="quay-dev">QD</span><span class="cfc-grow">quay-dev</span></button></div></details>
```

### Field

`cfc-field`. Text from the reader.

`data-state="invalid"` with the reason in `cfc-error`.

```html
<div class="cfc-field"><label for="f1">Name on the ticket</label><input class="cfc-input" id="f1"></div>
```

### Choice

`cfc-pick`. One or several answers.

Radio or checkbox.

```html
<fieldset class="cfc-pick"><legend>Who sells tickets?</legend><label><input type="radio" name="sell"><span>The office<small>as today</small></span></label></fieldset>
```

### Settings

`data-cf-settings`. On every page.

See `settings.md`.

```html
<button type="button" class="cfc-ib" aria-label="Settings" data-tip="Settings" data-cf-settings><i class="cfc-icon" data-icon="settings" aria-hidden="true"></i></button>
```

## Work

### Agreed work

`cfc-prog`. How much of all is done.

Seven states, see `charts.md`. `--v` is the number of tasks. With one project the row is called "All tasks".

```html
<span class="cfc-stackbar" role="img" aria-label="Ferry app: 21 Done, 2 Merged, 1 Ready to merge, 1 In progress, 5 To do, 1 On hold"><i data-k="done" style="--v:21" title="Ferry app: 21 done"></i><i data-k="merged" style="--v:2" title="Ferry app: 2 merged"></i><i data-k="ready-to-merge" style="--v:1" title="Ferry app: 1 ready to merge"></i><i data-k="in-progress" style="--v:1" title="Ferry app: 1 in progress"></i><i data-k="to-do" style="--v:5" title="Ferry app: 5 to do"></i><i data-k="on-hold" style="--v:1" title="Ferry app: 1 on hold"></i></span>
```

### Days

`cfc-days`. Completed per day.

`--v` is the height in pixels: value times 57, divided by the highest value. `data-k2` for the second kind.

```html
<div class="cfc-days" role="img" aria-label="Tasks merged: 4, 9"><span>4<i style="--v:12"></i>19</span><span>9<i style="--v:27"></i>20</span></div>
```

### Date strip

`cfc-strip`. When is all of it due.

Each block filters the list it names. The check refuses a block without a list.

```html
<div class="cfc-strip" role="group" aria-label="Tasks by date"><button type="button" data-due="overdue" aria-pressed="false" data-cf-filter="tasks" data-by="due" data-v="overdue"><span>Overdue</span><b>14</b><small>oldest 9 days</small><i style="--v:15%"></i></button></div>
```

### List with groups

`cfc-rows`. Find one of many.

Sort with `data-cf-sort="name"` and `data-name` on the row.

See `templates/list.html`.

### Board

`cfc-board`, `cfc-column`, `cfc-task`. Where is it stuck.

The columns are the states; "Group by" changes them.

See `templates/board.html`.

### Menu of an app

`cfc-shell` with `cfc-nav`. A tool with several places. A page alone has only the bar.

`data-nav`: open, folded. The round button collapses it, the choice is remembered. Settings stand at the foot, so the bar has no second gear. On a phone it lies at the bottom with four places and settings.

See `examples/fl-home.html`.

### More rows

`cfc-more`. Rows that are left out, with their number.

Opens on the spot.

```html
<details class="cfc-more"><summary>5 more</summary>...</details>
```

### Steps

`cfc-steps`. How far, in named steps.

`data-at`: done, now, end, stop.

```html
<ol class="cfc-steps"><li data-at="done">Saved<small>12:54</small></li>
<li data-at="now" aria-current="step">Delivered to run 12</li>
<li>Applied</li>
</ol>
```

### Plan

`cfc-plan` with `cfc-cells`. Steps with size and day.

One cell is one work day. `data-k`: done, now (somebody works at it today, may stand in several steps), none. `style="--most:6"` on the list is the number of days of the longest step, so that all cells are equally long. `<small>` in the name says what a step needs first. An overdue step: chip `overdue` with "3 days overdue, now 29 Dec".

See `templates/plan.html`.

### Gauge

`cfc-gauge`. How close to a limit.

`data-state="overdue"` over the limit, `--l` for the limit.

```html
<div class="cfc-gauge"><b class="cfc-strong">Server</b><span>15 of 40 sessions</span><i style="--v:38%;--l:80%" data-limit></i></div>
```

## Between people and agents

### Question

`cfc-ask`. One decision.

Open, saved. `cfc-about` says in one line what it is about, "Why this one" in the recommended option says why. After an answer the focus stands on "Change it". See `answers.md`.

See `templates/decision.html`.

### Your requests

`cfc-asks` in a group. What the person asked for.

Received, in progress, no update, done, not done.

See `examples/fl-asks.html`.

### People filter

`cfc-filter` with `cfc-pop`. "Assigned to me" and "Assignee".

Only where a repository switched it on.

See `examples/parts.html`, People.

### Talk

`cfc-talk`. A session and what was said.

`data-me` for the reader, `data-out` for output, folded.

See `templates/session.html`.

### Change

`cfc-diff`. Lines added and removed.

`data-kind`: add, del.

```html
<div class="cfc-diff" tabindex="0" role="group" aria-label="Change, line by line"><div data-kind="add"><span>46</span><span aria-hidden="true">+</span><span><span class="cfc-vh">added </span>one line</span></div></div>
```

### Note

`cfc-note` with `cfc-n`. A finding or comment with its number.

`data-open` when it is not settled.

```html
<div class="cfc-note"><span class="cfc-n">1</span><div><b>Round up or down?</b></div></div>
```

## Documents, figures, terminal

### Document

`cfc-doc`, `cfc-doc-l`, `cfc-toc`. Guides and reference.

Text never wider than 66 letters.

See `templates/guide.html`.

### Figure

`cfc-fig`. One picture that carries the page.

Caption, svg, table twin.

See `charts.md`.

### Table twin

`cfc-twin`. Under every chart.

```html
<details class="cfc-twin"><summary>Show as table</summary><div class="cfc-scroll"><table class="cfc-tbl"><thead><tr><th scope="col">Day</th><th scope="col" data-num>Tasks merged</th></tr>
</thead><tbody><tr><th scope="row">19 Dec</th><td data-num>4</td></tr>
</tbody></table>
</div></details>
```

### Terminal

`cfc-term`. Real output on a page.

`data-t`: ok, bad, you, run, cmd, q, rev.

```html
<pre class="cfc-term" tabindex="0"><span data-t="ok">✓</span> Version  <span data-t="q">newest</span></pre>
```
