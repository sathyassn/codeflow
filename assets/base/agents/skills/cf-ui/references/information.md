# Sort the information

Do this on paper before you open a template. It takes a few minutes and decides the page.

## 1. Who reads, and what do they do next

Write one line: "**Reader** opens this **when**, wants to know **what**, and then **does what**." If the last part is "nothing", ask whether a line in an existing page is enough.

## 2. Put each fact in one of five groups

| Group | Belongs there | Place on the page |
|---|---|---|
| Needs you | an open question, a step only the reader can do | first, the only raised part |
| Changed | what happened since the last visit | second, at most five points |
| Moves | what runs, who has it, until when | third, grouped |
| OK | what was checked and is fine | one line with a count |
| Over | history, evidence, sources | collapsed, at the end |

**A question inside another page.** Take the question block from `templates/decision.html`, put it first and let it be the raised part; lower the card that was raised. For a page that is sent as a file take it from `templates/question-sent.html`, which has no buttons. With several questions the one this page exists for is the block. The others stand right below in a flat card "Also waiting for you", each with its day, the most urgent first.

A fact older than two days that needs nothing goes to "Over". A fact that fits no group leaves the page.

## 3. Turn prose into points

At most **three points** beside Status, Waiting for and Upcoming, five in any other list, **14 words** each, one mark in front. The day, the person or the number becomes a chip at the end.

Before:
> Five sessions are building the payment and will be at it until 27 December, saved cards have been working on every phone since Thursday evening, we still need the choice of the card service from you today by 17:00.

After:

| | | |
|---|---|---|
| Status | running: Five sessions build the payment | until 27 Dec |
| | merged: Saved cards work on every phone | Thu 21:02 |
| Waiting for | needs you: Your choice of the card service | today, 17:00 |

Split a sentence only into facts it holds. **Invent nothing**: no date, no person, no reason that is not in the source. **Missing facts:** if the reader needs it to decide, write "Unknown" and why. If nobody would ask for it, delete the row. Never leave a slot, a zero or a guess.

## 4. Group, and let groups collapse

- More than seven like things want groups. Take the group the reader thinks in: project, epic, day, state.
- The header of a group is the control. It carries the name, the count and what still matters when it is closed: "2 active, 1 overdue, longest 1 h 25".
- Under a filter the header counts again: "1 of 3". A group without a hit hides and comes back with the filter gone.
- Rows that are left out have a line with their number: "5 more", and it opens them.
- Three groups or more get "Collapse all / Expand all".
- Put the group with a problem first and open. Collapse groups that are OK.

## 5. Choose the form by the question

| Question | Form |
|---|---|
| How much of all is done? | progress bar with seven states |
| How many are completed per day? | two numbers with small day bars, never added |
| When is it due? | date strip, date chips, target beside forecast |
| Which one? | list with groups, filter, search |
| Where is it stuck? | board |
| What differs? | comparison table, differences marked |
| How does it go? | flow figure |
| What was decided? | the decision first, then what was weighed |

## 6. Test it

Cover everything but the first screen. Does it answer the question? Then remove one part after the other. If nobody would miss it, it goes.
