# cf-docs-portal

The documentation of a repository.

- Astro builds the pages. What a reader clicks (search, versions, folds, the gear) is a React part.
- Three doors on the front page: Learn, Look up, Understand.
- A reference page has one order: what it does, form, options, answer, errors.
- An old version says so at the top and leads to the same page in the new one.
- A decision is shown once, in its own page. Others link to it.

## Use cases

| Case | What the reader needs | Template | Example |
|---|---|---|---|
| Front page | The first page of a documentation, with three entries. | `docs-front` | `examples/dp-front.html` |
| Guide | Explains how to reach a result, step by step. | `guide` | `examples/dp-guide.html` |
| Reference | Describes one command or setting, always in the same order. | `reference` | `examples/dp-reference.html` |
| Decisions | Lists all decisions, newest first. Replaced ones are marked. | `search` | `examples/dp-decisions.html` |
| Search | Lists guides first, then commands, then decisions. | `search` | `examples/dp-search.html` |
| Older version | Shows an old version, with a link to the same page in the new one. | `guide` | `examples/dp-version.html` |
| The commands of CodeFlow | Every command with its form and its errors. | `reference` | `examples/dp-reference.html` |

## Not drawn yet

- **Board inside a portal.** First we measure how much size it adds.
- **A second language.** No portal has one, and none is planned.
