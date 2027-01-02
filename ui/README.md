# cf-ui

cf-ui is the shared look and the React parts for CodeFlow pages and the Fleet Hub.
This is version 8.0.0-alpha.1.
The type check, the build, the tests and a browser check have not run yet.

## Folders

| Folder | Contents |
|---|---|
| `look/` | Tokens (`themes/`, `scale.css`, `depth.css`), the five themes, density, text size, fonts, icons and the sheet of `cfc-` classes. |
| `board/` | The reader for a board export in the board/v1 format, and for the states of a document of Agent Fleet. |
| `parts/src/` | The React parts. |
| `parts/parts.css` | The rules for the parts that `look/parts.css` does not hold. |
| `parts/reference/` | The page that shows every part with made-up data. |
| `parts/tests/` | The tests. |

`MANIFEST.json` holds the version of the package and the SHA-256 of every file that a consumer copies: `look/`, `board/`, `parts/src/`, `parts/parts.css`, `package.json` and `tsconfig.json`.
A change of one of these files needs a new checksum in the list.
`look/MANIFEST.json` is the list that came with the look.

## Parts

| Part | Shows |
|---|---|
| `StateSign` | The state of a task, an epic or a delivery, as a sign or a chip. The mark always has its word beside it. |
| `SourceMark` | Whether a value is verified, reported or unknown. |
| `ReportedNote` | A text that an agent or a person wrote, with who wrote it, the run and the time. |
| `Priority` | The priority of a task or a delivery. |
| `QueuePlace` | The place of a task in the queue. |
| `DueDate` | The due date, the first date and each move with its reason. |
| `DeliveryCard` | A delivery with its outcome, state, priority and due date. |
| `ProjectRow` | A project with its state counts and the time of its data. |
| `TaskBoard` | Tasks in one column for each state. |
| `TaskList` | Tasks in rows that the reader can sort. |
| `QueueRow` | One entry of the queue, with or without a task of a board. |
| `Command` | A command to copy, with the button "Copy command". |
| `FilterBar` | The filters for the board and the list. |
| `SidePanel` | The details of one item beside the page. |
| `EmptyState` | A view that has no items. |
| `OldData` | Data that is older than the page allows. |
| `LeftOutNote` | The rows that the reader left out of a board, each with what is wrong. |
| `UnknownValue` | A value that the board does not hold. |

## States

A part takes a state only from the functions of `cf-ui/board`.
`readBoard` checks the export. `taskViews`, `deliveryViews` and `conditionViews` return the tasks, the deliveries and the conditions of the goal with their states.
A state that these functions did not make is drawn as Unknown.
A state of a board is never shown as reported.
A text that an agent wrote goes into `ReportedNote`.

```tsx
import { readBoard, taskViews } from 'cf-ui/board';
import { TaskBoard } from 'cf-ui/parts';

const board = readBoard(exportedJson, { now: readAt, project: 'Ferry app' });
const tasks = taskViews(board);

<TaskBoard tasks={tasks} onOpen={(task) => open(task.id)} />;
```

| Case | What the reader does |
|---|---|
| The state says `done`, and the board holds the merge on `main`: `on_main` is `proven`, and `facts.merge_on_main` has a commit and a source | The state is Done. When the record does not say `complete`, it is Merged. |
| The state says `done`, and the merge is not in the board | The state is Not proven. Its first reason names what is missing. |
| A delivery, a condition or an epic says `done`, and a task that it names is not on `main` in the same board | The state is Not proven. Each such task is named. |
| The record says `complete` and no merge on `main` was found | The state is Not proven. |
| The board lists no source `git` with `read: true` | Each state is Unknown, with the reason. |
| A row has a fault, or its id stands twice | The row is left out, and the rest of the board is read. `boardLeftOut` names each such row, and `LeftOutNote` shows the list. For a doubled id none of its rows is shown. |
| `now` is more than 24 hours after `repository.as_of` | Each state is Unknown, and the sign adds "last known" with the state and the time of the board. Priority, dates and people stay. |
| `repository.as_of` lies more than two minutes after `now` | Each state is Unknown with the reason "the time of the board lies in the future". Two minutes are allowed for a difference between clocks. |
| `age` is given: `{ current, asOf }` | The reader takes this verdict of its caller and calculates no age of its own. `now` is not used. With `current: false` each state is Unknown, and "last known" carries `asOf`. |
| Neither `now` nor `age` is given | Nobody judged the age. Each state is Unknown with the reason "the age of the board is not known", and `boardSource` is Unknown. The reader never uses the clock of the browser. |
| A `project` is given | Each task carries it. `taskKey` gives "Ferry app/TSK-102", so the tasks of two boards can stand in one list. The places of the queue use the same key. |

`readFleetStates` reads the states of a document of Agent Fleet with the schema `agent-fleet-hub/v1`.
The Rust program calculated these states. The function gives each state object its words from `look/states.json`.
The caller gives its verdict about the age of the document in `age`: `{ current, asOf }`.
Without that verdict, or with `current: false`, each verified state is Unknown with the reason, and "last known" carries what the document said.
A verified state needs a source with a name and a time of its read. Without them it is Unknown.
A value with the basis `reported` is never a state such as Done. Its state is Reported, with who wrote it, the run and the time, and the stored value stands beside it. Reported is not counted.
`QueueRow` shows such an entry under the word Reported with the run and the time.
A source with a problem, and a value, kind or basis that this version does not know, gives Unknown with the reason.
When the state object of an old source holds `last_known` (`value`, `name`, `at`), the sign adds "last known" with that state and its time. The value decides which state it was.

```tsx
import { readFleetStates } from 'cf-ui/board';

const states = readFleetStates(viewDocument, { age: { current: isCurrent, asOf: readAt } });
<StateSign state={states.of(entry.state)} showReason />;
```

Where a count comes with the data, the part takes it: `done` and `total` of `ProjectRow`, `tasks` of `DeliveryCard`, `counts` of `TaskBoard`, and `shown`, `total` and the option counts of `FilterBar`.
`ProjectRow` always counts the checked rows itself, and Done is never higher than the rows prove. A task that is Unknown or Not proven is a task: it is counted and named.
When `done` and `total` of the data say something else, the row shows what it counted and adds "last known: the document says ...".
When its source is not verified, it shows the numbers of the data as "last known" with the time of the source.

A title is a link only when its address starts with `https://` or leads to a place of the program itself: `/path`, `./path`, `../path`, `#mark` or `?query`. `allowedHref` makes this check. Any other address leaves the title as text.
A place of the program is resolved against the address of the program, never against the base address of the page, and it is a link only when the result has the same origin. The link carries that full address.
In a browser the address of the program is the address of the window. A page that is drawn on a server sets it with `setProgramAddress`; without it a relative link is not drawn.

A page that loads `look/cf-ui.js` calls `repairAddressMark()` before the script runs. The script stops on an address mark with a broken percent sign, such as `#50%`, and this function takes such a mark out of the full current address. It never stops the start of the page.

A page that uses the parts loads `cf-ui/look/cf-ui.css` and `cf-ui/parts/parts.css`.
`parts/src/index.ts` lists every part and the type of its properties.

## Change the look

The sheets read every type size, weight, line height, letter spacing, space, size, radius, shadow and colour from a token. A new look exchanges these files and leaves the sheets as they are:

| File | Holds |
|---|---|
| `look/themes/*.json` | Typefaces, corners and colour roles of each theme. |
| `look/scale.css` | Type sizes, weights, line heights, letter spacing, space, sizes, small radii, strokes, shadow offsets, tint strengths and the bar colours. |
| `look/depth.css` | Tones, lines, shades and shadows, made from the theme roles. Its sections 4 to 9 are rules. |
| `look/icon/*.svg` | The four app icons, which cannot read a token. |

Then run `node scripts/look.mjs` in `ui/`. It makes `look/themes.css`, the corners in `look/radius.json`, the colours in `look/terminal.json` and the paper colours in `look/scale.css` from the theme files (the last two from Clear), and writes both checksum lists. `node scripts/look.mjs --check` only reports what is not current.

`npm test` must be green, above all `parts/tests/look.test.mjs` (the made files and the checksums are current) and `parts/tests/sheet.test.mjs` (no sheet writes a design value as a literal, every token read is defined, and the load order holds).

Zero, 100 % and 50 %, hairlines of 1 to 3 px, the drawing of a mark and the breakpoints stay fixed in the sheets. The steps of `look/scale.css` are numbered by value (`--cf-space-1` is the smallest space), so an exchange changes values; it cannot give one place another step.

## Themes and settings

The look holds five themes: Clear, Mulberry, Almanac, Console and Ember.
Each theme has a light and a dark appearance.
The page sets them with attributes on the `html` element.

| Attribute | Values |
|---|---|
| `data-cf-look` | `clear`, `mulberry`, `almanac`, `console`, `ember` |
| `data-cf-theme` | `light`, `dark` |
| `data-cf-density` | `compact`, `comfortable`, `spacious` |
| `data-cf-text` | `small`, `normal`, `large`, `larger` |
| `data-cf-motion` | `system`, `off` |

A team adds a theme of its own as a separate sheet with rules for `[data-cf-look="<key>"]`.
The page names its themes in `<meta name="cf-looks" content="clear=Clear,<key>=<Name>">`, and `look/settings.js` reads that list.

## Commands

The commands run in `ui/` with Node 26.15.1 and npm 11.17.0.

| Command | Result |
|---|---|
| `npm ci --ignore-scripts` | Loads the packages that `package-lock.json` pins. |
| `npm run check` | Checks the types. |
| `npm run build` | Writes the JavaScript and the type files to `dist/`. |
| `npm test` | Runs the tests. The tests of the parts read `dist/`, so the build runs first. |
| `npm run page` | Writes the page of all parts to `parts/reference/out/`. |
| `node scripts/look.mjs` | Makes the files that follow from the theme files and writes both checksum lists. |

## Limits of this version

- No test runs in a browser yet. The tests render each part to markup on the server.
- `look/MANIFEST.json` names the draft of the look, `8.0.0-draft.3`. The version of the package stands in `MANIFEST.json` and `package.json`.
- `look/cf-ui.js` and the sheets of the look are copies of the look. Here they changed only to read their values from tokens (`look/scale.css`); the look itself did not change. Four faults of the look are written down for its owner; `parts/parts.css` and `repairAddressMark` hold a repair for two of them.
- When a browser refuses the repair of a broken mark in the address, the mark stays, and the script of the look can stop before the filters work. Reloading the page without the mark helps.
- `setProgramAddress` counts for the whole program. A server that draws pages for more than one address at the same time is not supported.
- The reader checks a state word against the same document only. It cannot see whether the export itself read Git correctly.
- The states Archived and Replaced are not part of this version.
- The package is private and is not published to a registry.
