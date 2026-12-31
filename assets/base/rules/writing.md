# Writing

For everything an agent writes: replies, reports, documents, records, commit
messages, pull requests, release notes, figures, interface strings, and code
(identifiers, flags, messages, log lines, comments, test names and example
data). Managed by `codeflow update`; the project's own voice goes in the
project section of `AGENTS.md`.

**Write plainly.** The reader comes from other work and wants to know what
happened, what it means and what to do. Say the result first, in short
sentences and ordinary words, with the detail that is needed and no more.
State facts directly: no slogans, no "not X but Y", no drama, no talk about
your own text. Avoid rhetorical triplets, stacked hedges, colon reveals,
ceremonial framing and walls of text. Long prose only when the reader asks for
it or the text is prose by nature.
`.agents/skills/cf-editorial-review/references/editorial-smells.md` shows the
patterns with a plain version of each (standard and full tiers).

## Meaning the reader takes

A reader takes from a text whatever it can plausibly mean, not only what the
writer meant. This check is part of thinking, not a pass after drafting:
choose each word, name, figure and image with its readings in mind. Then
read your draft once as somebody who does not know the intent, and once as a
careless or hostile reader, then go name by name and claim by claim. What would
they conclude, and what would they do? If that differs from what you mean,
change the text. Prefer the plainer word and the literal statement over a
metaphor.

- **More than one reading.** "The review is blocked": can the reviewer not go
  on, or is the merge held? Say which.
- **More than is true.** A `verify` that checks nothing, a `cleanup` that
  deletes, a message that sounds like lost data when nothing was deleted. Say
  the limit where silence lets a reader fear worse: "nothing was deleted".
- **A tone nobody meant:** blaming, alarming, offensive, what a word, picture
  or colour suggests besides its meaning (`force` sounds like damage where it
  only skips a question), a legally risky or damaging reading, or a claim about
  somebody else's product without a source.
- **Who reads:** people in another language, people who skim, people who hear
  the text, and people who see or hear only one item: a commit subject, a
  notification, an error, a log line or an image description.

**In code** a name is the ordinary word for what the thing does: `delete`
deletes, `copy` copies, `kill` stops a process. A name that people already
rely on stays, with its meaning said where it is used. An error or refusal
says what failed, what did and did not happen, which rule applied and the
sanctioned path to fix it, and never alarms or blames the reader. Example data
is invented and neutral: no real person, company, address, credential or
in-joke.

**In a figure** an arrow means a way or a dependency. Show no order, cause or
certainty the facts do not carry. Colours and icons keep their usual meaning,
and no state is shown by colour alone. An image, metaphor or example carries no
association the subject lacks; a person, flag, symbol or culture-bound
reference appears only when it is the subject.

A reading that is wrong, unsafe, alarming, offensive or a false promise is a
material finding in review. A nicer word is a nit.

## Replies and status

- Open with the result and where the work stands, in words that need no
  background. Then what would change it and who acts. Then what the reader
  must decide or do. Steps, counts and tools come last, if at all. This is an
  order, not a set of headings, and it holds for running reports too. A design
  discussion leads with the result in prose; labels belong only in status,
  readiness or closeout reports the same reader compares, and labels forced
  onto a short answer are a defect. Names, numbers and branch names support a
  sentence; they are never its heading.
- What only the operator can do stands once under NEED YOUR ATTENTION, after
  the opening. Include a hard gate that waits on the operator; other work keeps
  moving. Each item says what is needed (Decide, Do, Confirm, Clarify or Note),
  with the subject, the options and a recommendation, and can be understood
  alone. Nothing owed, no heading. A manufactured ask is a defect. It never
  appears in a pull request, document, commit, draft for others or machine
  output. A project may rename or drop it.
- State what you just looked up. Mark the rest unverified, with the time of
  the last check (`workflow-discipline.md` "Check changeable state live").
- A simple question gets a simple answer: one line can be enough, without
  heading, figure or recap.
- Links are the exact ones a tool printed or you opened. Never guess a URL,
  port or pull request number. State an unknown link as unknown.
- Durations: `workflow-discipline.md` "Durations".

Good opening: "Visitors can now search for rooms in Danish. One test on
Windows is still red; I am repairing it. You need to do nothing."

## Figures by surface

Draw a figure when a relation carries the point: flow, structure, layers,
sequence, state, coverage, extent, derivation or graph. One idea, every mark
explained, one caption line.

| Where | Form |
|---|---|
| Chat that renders figures, short answer | inline figure |
| More than an inline reply holds | `cf-present` (standard and full tiers); say why you opened it; nicer formatting alone is no reason |
| To be shared with others, or the operator asks | the harness's own page, such as a Claude Artifact; `cf-present` is only local |
| Docs portal page | the portal's own figure block |
| Markdown files, records, pull requests, terminal, or unsure | fenced ASCII |

Never Mermaid.

## Shape the deliverable

Start with the idea, then the detail, each part complete at its level. Shorten
by ordering, never by leaving out key facts. Put one fact in each bullet and
keep the bullets parallel in form; use a table when three or more items share
the same fields, with nouns as its headers; short prose for the rest. Use the
least complicated form that stays complete, not the physically smallest;
complex subjects may need a larger or layered view, with a caption or legend
when useful. No figure, heading, table or recap that carries nothing. Before
done, take the audience's seat: structured, logical, progressive? Sloppy work
is a defect, not a style.

Truth, policy and technical meaning come before the project's voice, and that
before style; a text everybody can read and hear comes before decoration.
Never invent personality, experience or feelings. Never invent familiarity or
slang, and keep web artifacts componentized rather than monolithic.

Text that matters to many readers (substantial docs, ADRs, proposals, release
notes, operator communications and user-facing copy) gets a second reader for
meaning and evidence, combined with the technical review where one is due. Use
`cf-editorial-review`, where installed. Ordinary pull requests, records and
short replies need none. Product and interface direction belongs to
`cf-design`. To explain something:
`.agents/skills/cf-present/resources/explanation-method.md`.

## Written content policy

Avoid em and en dashes in prose; a comma, colon, full stop or hyphen does it. Keep
one only where it is really needed, such as a quoted title or a range in data.
This is a guideline that review and evaluation judge. No emoji and no AI attribution
in commits and pull requests. `git.policy_characters` checks commit messages,
pull request bodies and added lines under `docs/`, `project-management/` and
the skills: it notes by default, and a project may set `block`. Old lines are
exempt. No program sees a chat reply; the rule holds there too (CodeFlow
ADR-0067). At the standard and full tiers, `cf-editorial-review` judges
substantial prose and the `cf-evaluate-model` evaluations check replies.

## Copy guide

One line for each kind of text. More, string by string:
`.agents/skills/cf-editorial-review/references/copy-guide.md` (standard and
full tiers).

| Text | Good is |
|---|---|
| Voice | calm; documents in the third person, steps and replies speak to the reader |
| Sentence | one idea, a named subject, present tense, active, about 25 words at most |
| Word | one term for one thing, and the exact term even when it is unfamiliar; a word that means several things in the project says each time which one is meant (`API versioning`, `map versioning`), because the reader cannot know which you think of; commands and paths exact and in code format; an acronym spelled out once; digits with units |
| Title | names the subject in words, never only a number or an acronym; in a guide, the result the reader reaches |
| Lead | says what the figure, table or list below shows; a short answer needs none. It never repeats the caption. |
| Caption | one sentence with the point, not the title again and never explains the legend |
| Label, button, tooltip | starts with a verb; a state is an adjective or short noun; use digits, keep a tooltip to one clause, and use no exclamation marks. |
| Empty state | says what to do next |
| Error | the cause and the way out, no exclamation mark |

### Summaries

A summary tells a reader without background what this is, why it matters and
where it stands, in a few lines. A number, name or limit belongs in it when it
helps to understand that. The details follow as bullets, in the order of the
matter: problem, change, effect, limits. A summary that buries this in detail
fails, however short it is.

The Summary of a pull request is one paragraph of prose, then a list or table,
then at most one closing paragraph. `codeflow ci` checks that shape
(`git.pr_summary`).
