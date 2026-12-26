# cf-ui

cf-ui is the shared look and the React parts for CodeFlow pages and the Fleet Hub.
This is version 8.0.0-alpha.1.
The type check, the build, the tests and a browser check have not run yet.

## Folders

| Folder | Contents |
|---|---|
| `look/` | Tokens, the five themes, density, text size, fonts, icons and the sheet of `cfc-` classes. |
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
| The work is on `main` and the record does not say `complete` | The state is Merged. |
| The record says `complete` and no merge on `main` was found | The state is Not proven. |
| `now` is more than 24 hours after `repository.as_of` | Each state is Unknown, and the sign adds "last known" with the state and the time of the board. Priority, dates and people stay. |
| `age` is given: `{ current, asOf }` | The reader takes this verdict of its caller and calculates no age of its own. `now` is not used. With `current: false` each state is Unknown, and "last known" carries `asOf`. |
| Neither `now` nor `age` is given | No age is checked. The reader never uses the clock of the browser. |
| A `project` is given | Each task carries it. `taskKey` gives "Ferry app/TSK-102", so the tasks of two boards can stand in one list. The places of the queue use the same key. |

`readFleetStates` reads the states of a document of Agent Fleet with the schema `agent-fleet-hub/v1`.
The Rust program calculated these states. The function gives each state object its words from `look/states.json`.
A value with the basis `reported` keeps the name of who wrote it and the time.
A source with a problem, and a value, kind or basis that this version does not know, gives Unknown with the reason.
When the state object of an old source holds `last_known` (`value`, `name`, `at`), the sign adds "last known" with that state and its time. The value decides which state it was.

```tsx
import { readFleetStates } from 'cf-ui/board';

const states = readFleetStates(viewDocument);
<StateSign state={states.of(entry.state)} showReason />;
```

Where a count comes with the data, the part takes it: `done` and `total` of `ProjectRow`, `tasks` of `DeliveryCard`, `counts` of `TaskBoard`, and `shown`, `total` and the option counts of `FilterBar`.

A page that uses the parts loads `cf-ui/look/cf-ui.css` and `cf-ui/parts/parts.css`.
`parts/src/index.ts` lists every part and the type of its properties.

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

The commands run in `ui/` with Node 26.4.0 and npm 11.17.0.

| Command | Result |
|---|---|
| `npm ci --ignore-scripts` | Loads the packages that `package-lock.json` pins. |
| `npm run check` | Checks the types. |
| `npm run build` | Writes the JavaScript and the type files to `dist/`. |
| `npm test` | Runs the tests. The tests of the parts read `dist/`, so the build runs first. |
| `npm run page` | Writes the page of all parts to `parts/reference/out/`. |

## Limits of this version

- No test runs in a browser yet. The tests render each part to markup on the server.
- `look/MANIFEST.json` names the draft of the look, `8.0.0-draft.3`. The version of the package stands in `MANIFEST.json` and `package.json`.
- `look/settings.js` and `look/cf-ui.js` are not final. Their browser test has not run.
- The states Archived and Replaced are not part of this version.
- The package is private and is not published to a registry.
