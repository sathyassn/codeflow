# Lore

Keeps documents in order as plain text files.

- Terminal first. A reader with search and list comes with the shared views.
- Every hit shows the line that matches and how old the document is.
- A check prints only what is wrong, then the next command.
- **Private content is never printed**, only its kind and place.

## Use cases

| Case | What the reader needs | Template | Example |
|---|---|---|---|
| Find | Finds documents by a word, with the matching line and the age. | `terminal.txt` | `examples/lo-find.txt` |
| A document | One text, easy to read, with its age and its neighbours. | `guide` | `examples/dp-guide.html` |
| Due dates | Which papers end soon. | `terminal.txt` | `examples/lo-find.txt` |
| State of the index | Lists all documents: OK, due, or without an owner. | `report` | `examples/lo-index.html` |
| Check | Checks all documents before a commit and prints only problems. | `terminal.txt` | `examples/lo-check.txt` |
| Private content found | Private content was found in a public place. Prints only its kind and place. | `terminal.txt` | `examples/lo-private.txt` |

## Not drawn yet

- **Reader with search.** It comes with the shared views, after version 8.0.
