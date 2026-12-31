# Copy: read every line before you hand over

These rules hold for headings, labels, text, notes, empty states and captions, in pages and in terminal output.

1. **A heading names what the section holds.** Use a plain noun. No slogan, no group of three, no teaser. Only the title of the page may be a sentence, and then it states the main fact: "One of four projects is overdue".
2. **A sentence states one fact or one request.** Say who does what by when. Cut a sentence if the reader loses nothing.
3. **No text about the page itself.**
4. **No contrast for effect, no closing line that sums up a feeling, no praise of the work, no reassurance.**
5. **No invented names for ordinary things.** Use the word the reader already uses. Explain a technical word once, where it first appears.
6. **No figurative words** where a literal one exists.
7. **Buttons and labels:** a verb with its object, or a plain noun. The same word for the same thing on every page.
8. **Do not chop a sentence into fragments to look short.** Write plain, complete, short sentences.
9. **Say nothing twice on one page.** The detail stands in one place, the rest links to it.

## Test before you hand over

1. Read only the headings.
2. Read the first sentence of each section. A reader who knows nothing must be able to say what is asked and by when.
3. Read each line aloud. Would a colleague write it like this in a mail? If not, rewrite it.
4. Run `check.py`. It marks the obvious cases with "look at". They do not stop the page, but each one needs a decision.

## Ten lines from our own pages, and what they say now

| Before | Now | Rule |
|---|---|---|
| Rounder, by one rule | Rounder corners | 1 |
| One module, and a skill that explains it | Module and skill | 1 |
| How nothing drifts apart again | Generated files | 1 |
| To say to a stranger what it is and how to start. One claim, one proof, one button. | Tells a new visitor what the tool does and how to start. | 1, 8 |
| Six blocks of time, each one filters. No date is a block of its own, so it cannot hide. | Press a block to filter the list. Tasks without a date have their own block. | 2, 6 |
| The amount is drawn, so a slip shows as a short row. One key, one date form, one mark for a version. | A delay shows as a shorter row. | 2, 3 |
| Height says how soon something needs your hand, never which state it is in. | A part stands higher when it needs your action sooner. | 4, 6 |
| Three doors, not a list of all pages. | The first page, with three entries. | 4, 6 |
| The look moves slowly, the numbers move all day. | The look changes with a release. The numbers change during the day. | 6 |
| One field needs you. Nothing is lost when you close the page. | One field is wrong. Your entries are kept. | 4, 7 |
