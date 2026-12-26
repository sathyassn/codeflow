# cf-ui

cf-ui is the shared look and the React parts for CodeFlow pages and the Fleet Hub.
This is version 8.0.0-alpha.1.
The type check, the build, the tests and a browser check have not run yet.

## Folders

| Folder | Contents |
|---|---|
| `look/` | Tokens, the five themes, density, text size, fonts, icons and the sheet of `cfc-` classes. `MANIFEST.json` holds a checksum for each file it lists. |
| `board/` | The reader for a board export in the board/v1 format. |
| `parts/src/` | The React parts. |
| `parts/parts.css` | The rules for the parts that `look/parts.css` does not hold. |
| `parts/reference/` | The page that shows every part with made-up data. |
| `parts/tests/` | The tests. |

## Parts

| Part | Shows |
|---|---|
| `StateSign` | The state of a task, an epic or a delivery, as a sign or a chip. The mark always has its word beside it. |
| `SourceMark` | Whether a value is verified, reported or unknown. |
| `ReportedNote` | A text that an agent wrote, with its run and its time. |
| `Priority` | The priority of a task or a delivery. |
| `QueuePlace` | The place of a task in the queue. |
| `DueDate` | The due date, the first date and each move with its reason. |
| `DeliveryCard` | A delivery with its outcome, state, priority and due date. |
| `ProjectRow` | A project with its state counts and the time of its data. |
| `TaskBoard` | Tasks in one column for each state. |
| `TaskList` | Tasks in rows that the reader can sort. |
| `FilterBar` | The filters for the board and the list. |
| `SidePanel` | The details of one item beside the page. |
| `EmptyState` | A view that has no items. |
| `OldData` | Data that is older than the page allows. |
| `UnknownValue` | A value that the board does not hold. |

## States

A part takes a state only from the board reader.
`readBoard` checks the export, and `taskViews` and `deliveryViews` return the items with their states.
A state that the reader did not make is drawn as Unknown.
A state is never shown as reported.
A text that an agent wrote goes into `ReportedNote`.

```tsx
import { readBoard, taskViews } from 'cf-ui/board';
import { TaskBoard } from 'cf-ui/parts';

const board = readBoard(exportedJson);
const tasks = taskViews(board);

<TaskBoard tasks={tasks} asOf={board.repository.as_of} onOpen={(task) => open(task.id)} />;
```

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
- `MANIFEST.json` does not list `look/states.json` or `parts/parts.css`.
- The states Merged, Archived and Replaced are not part of this version.
- The package is private and is not published to a registry.
