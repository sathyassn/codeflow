---
name: cf-ui
description: The shared look, parts and page templates of CodeFlow, Agent Fleet, Lore, the Workstation Kit, the account switcher and every repository that uses them. Load it before you build or change any page, report, plan, decision, status page, board, documentation page or terminal output for one of these tools, and before you review one. It gives you a working template for each kind of page, the parts with their states, the settings gear, the themes and a check that must pass. Not for the look of a product you build for customers.
---

# cf-ui

The parts for all our tools are ready. Choose them, fill them and check the page. Do not draw a button, a mark or a colour yourself.

## Steps

1. **Say the question in one sentence.** What does the reader want to know or decide, and what do they do next? No question, no page.
2. **Pick the page kind** in the table below and copy its template with `python3 -I scripts/new.py <template> <your-page>.html`. Look at the example of the same kind first.
3. **Sort before you draw.** Read `references/information.md`. The answer goes on top, three points at most, the rest in a collapsed group.
4. **Fill the slots.** Every `{{slot}}` says what belongs there. Delete a part you have no facts for. Never invent one.
5. **Read the copy.** Go through every line with `references/copy.md`, before every hand-over.
6. **Run the check and look at the page.** Run `python3 -I scripts/check.py <page>`. Then open the page at 1440 and 390 wide, light and dark, and look at it (`page.html?cf-mode=dark&cf-theme=ember` shows it that way once). Any browser will do, also one without a window that writes a picture. A page that passes the check and was not looked at is not done.

To send a page as one file: `python3 -I scripts/bundle.py <page> <out.html>`.

## Which page

| The reader asks | Template | Example |
|---|---|---|
| How does it stand right now? | `status` | `examples/ow-status.html` |
| What happened since the last time, and what must I do about it? | `report` | `examples/fl-home.html` |
| In which order, how large, by which day? | `plan` | `examples/cf-plan.html` |
| What should we do? | `decision` | `examples/cp-decision.html` |
| What should we do? As a file, the answer comes by chat | `question-sent` | `examples/cp-decision.html` |
| What was decided, and why? | `decision-record` | `examples/cf-decision.html` |
| What differs, and which is better for us? | `compare` | `examples/cp-compare.html` |
| Does this group of tasks make its day? | `epic` | `examples/cf-epic.html` |
| Where are the tasks stuck? | `board` | `examples/cf-board.html` |
| Which task is it? | `list` | `examples/cf-list.html` |
| Did it pass, and what do I run next? | `test` | `examples/cf-test.html` |
| May it go in? | `review` | `examples/cf-review.html` |
| What changed, line by line? | `diff` | `examples/cp-diff.html` |
| Which facts are missing? | `form` | `examples/cp-form.html` |
| What is different in the new version? | `revision` | `examples/cp-revision.html` |
| Is this still open? | `closed` | `examples/cp-closed.html` |
| How long will it take, and how sure is that? | `estimate` | `examples/cf-estimate.html` |
| Where do I start? | `docs-front` | `examples/dp-front.html` |
| How do I get this done? | `guide` | `examples/dp-guide.html` |
| What exactly does this take and give? | `reference` | `examples/dp-reference.html` |
| Where is it? | `search` | `examples/dp-search.html` |
| What happened, what waits for me? | `home` | `examples/fl-home.html` |
| How does this repository stand? | `repository` | `examples/fl-repo.html` |
| What does this session do, and what was said? | `session` | `examples/fl-session.html` |
| Does everything work? | `health` | `examples/fl-health.html` |
| Why do I see nothing, or something old? | `state` | `examples/fl-error.html` |
| How do I set this up? | `create` | `examples/fl-create.html` |
| How does it work? | `explainer` | `examples/ow-explainer.html` |
| What does this command say? | `terminal.txt` | `examples/cf-doctor.txt` |

Two fit? Take the one whose question the reader would say aloud. Nothing fits? Take `status` for "how does it stand", `explainer` for "how does it work", `decision` for "what should we do".

## What to read next

| When | File |
|---|---|
| Always, once | `references/information.md`, `references/writing.md` |
| Before every hand-over | `references/copy.md` |
| Which part, with which states and markup | `references/components.md` |
| Order, spacing, height, corners | `references/layout-depth.md` |
| A state, a mark, a word for it, and where a statement comes from | `references/marks-words.md` |
| Any number that wants a picture | `references/charts.md` |
| Due dates, forecast, priority, queue, people | `references/dates-priority.md` |
| A question to a person, or what a person asked for | `references/answers.md` |
| The gear, themes, a theme of your own | `references/settings.md` |
| Keyboard, screen reader, phone, print | `references/accessibility.md` |
| Where numbers come from, how old they are, the data file | `references/data.md` |
| A new repository, React, versions, who holds what | `references/module.md` |
| The thinking behind it | `references/principles.md` |
| The use cases of one tool | `references/tool-codeflow.md`, `tool-cf-present.md`, `tool-docs-portal.md`, `tool-agent-fleet.md`, `tool-lore.md`, `tool-workstation-kit.md`, `tool-account-switcher.md`, `tool-own-pages.md` |

## Fixed rules

- **Every page has the gear**, top right on a page, at the foot of the menu in an app. It is one line of markup and one script.
- **No literal colour, no own shadow, no own corner.** Roles only: `var(--cf-text)`, never `#111`.
- **Nothing loads from outside.** Fonts, icons and scripts lie beside the page or inside it.
- **No running text over two lines.** Points have one mark, 14 words at most, and the day or person as a chip.
- **State is a mark and a word**, never colour alone. A blue mark means work goes on now. An amber mark means it waits for the reader. No other mark is blue or amber.
- **One raised part on a page**: what needs an action of the reader.
- **Every chart has its table** under "Show as table".
- **An unknown value says "unknown"** and why. It is never zero, never a dash, never left out.
- **A real question in a sent file has no buttons.** It says where to answer. A sample says that it sends nothing. A page never permits a merge, a release, a deletion or access to a secret.
- **Nothing private in a public repository**: no names of people, customers, accounts, no keys, no addresses.

## In this folder

`assets/` the sheet, scripts, themes, marks, icons and fonts. `templates/` empty pages. `examples/` finished ones, all with an invented ferry line. `scripts/` `new.py` starts a page, `check.py` tests it, `bundle.py` makes one file, `theme_css.py` makes and tests a theme. `test_check.py` proves the check, `test_behaviour.py` presses every filter, menu and view of the examples in a browser. `NOTES.md` says what changed in the shared files.
