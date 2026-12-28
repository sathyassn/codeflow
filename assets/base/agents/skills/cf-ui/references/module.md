# The module, and how a repository gets it

The skill tells you **which** part. The module **is** the part. Both are made from one source, so they cannot differ.

## Four layers

| Layer | What | Needs React |
|---|---|---|
| 1 Look | tokens, sheet, marks, icons, themes, settings gear | no |
| 2 Parts | button, card, group, chip, menu, dialog and the rest | yes, on shadcn with Base UI |
| 3 Views | board, list, epic and task, progress, date strip, "What's new", reader, session list | yes |
| 4 Terminal | colours and signs, `.codeflow/ui/look/terminal.json` | no |

**One React base for everything a person clicks:** the Fleet Hub, the board and list of CodeFlow, the reader of Lore, and cf-present. The documentation portal is built by Astro and uses the same React parts for what people click. Layer 1 works alone: a plain page saved as one file needs no React. That is what the templates here are.

| Tool | 1 | 2 | 3 | 4 |
|---|---|---|---|---|
| CodeFlow | yes | yes | yes, one repository | yes |
| Agent Fleet | yes | yes | yes, all repositories, plus agents, scheduled jobs, health | |
| Lore | yes | yes | reader, search, list | yes |
| cf-present | yes | yes | | |
| Documentation portal | yes | yes | later, the size is measured first | |
| Workstation Kit | | | | yes |
| Account switcher | its history page | | | yes |

This folder holds layers 1 and 4. Layers 2 and 3 come with version 8.0. Their parts keep the class names, state words and data file described here, so a page made today moves over without a new design.

## Who holds what

| Repository | Holds |
|---|---|
| **CodeFlow**, public | the source of module and skill. Each release carries the built module with its version and a checksum for each file |
| **Agent Fleet**, public | one **fixed version** of the built module, and its own places |
| **The fleet of a team**, private | bots, people, projects, queue, requests, settings, a private theme. It uses Agent Fleet at a fixed version |
| **Lore and other tools** | a fixed version of the module, taken from the release the same way |

So nobody needs CodeFlow to use Agent Fleet or Lore. And nothing private ever goes up: a public repository holds invented sample data only.

## In a new repository

1. **It uses CodeFlow:** `codeflow update` brings this folder and says which version it is. Do not copy files by hand.
2. **It does not use CodeFlow:** take the built module from a release. Put it in one folder, for example `vendor/cf-ui/`, with `VERSION`, the checksums and the licences.
3. Start a page with `scripts/new.py`. It copies the template and points it at the look in `.codeflow/ui/look`.
4. Add `python3 -I scripts/check.py <pages>` to the checks that stop a merge.
5. Want a look of your own? Make a theme (`settings.md`). Do not change the sheet.
6. **To move to a newer version:** change the version, compare the checksums, run the check, look at your pages. Never change a file inside the copy; the check compares it with `.codeflow/ui/look/MANIFEST.json`.

A missing part belongs in the source, not in your repository. Say which question it answers and where you met it.

## Licences

The code follows the licence of CodeFlow. Fonts: SIL Open Font License 1.1. Icons: ISC, from Lucide. Their texts lie in `.codeflow/ui/look/licences/` and travel with every copy.
