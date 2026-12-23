# Outcome audit and project review notes

This guide shows how a requested outcome travels from a brief into a spec, an
epic and a task, and where it can be replaced by a checklist. It also shows how
a project keeps its own review concerns in `.codeflow/review-notes.md`. The
planning rules live in the `cf-plan` skill; the record sections live in the
`spec`, `epic` and `task` templates.

## Audit: what each planning stage keeps

Four things must survive every stage: the **user** who gains something, the
**observable result** that user sees, the **failure boundary** (when work stops,
what the caller sees, what stays intact) and the **proof** that names the
evidence.

| Stage | User | Observable result | Failure boundary | Proof |
|---|---|---|---|---|
| Brief | Problem and audience (clarity checklist item 1) | Outcome and public behavior (item 2) | Scope boundary and recovery constraints (item 3) | Acceptance criteria with evidence (item 4) |
| Spec | `## Outcome`: who can do what | `## Outcome`: how they can tell it worked | `## Failure boundaries`: inputs that stop the operation, the response, the state left unchanged | `## Edge cases`: expected result for each limit, plus the spec's acceptance statements |
| Epic | `## Outcome` value line | `## Outcome` value line and `## Deliverables` | `## Failure boundaries`: where the journey fails across tasks and how the user recovers; `## Edge cases` | Epic acceptance criteria, each marked `(journey)` where it names a path |
| Task | `## Outcome` line | `## Outcome` line and `## Deliverables` | `## Failure boundaries` and `## Edge cases` with concrete inputs | `## Acceptance Criteria`, each `(serves EPC-NNN AC-m)` with named evidence |
| PR and review | The task's `## Outcome` | The reviewer re-reads the outcome, not only the criteria | The reviewer checks the boundary cases the task lists | The criterion's named evidence; an unsupported claim is a defect |

### A gap that was found and corrected

Before TSK-1718 the `spec` template had no `## Outcome` section and none of the
three templates had a `## Failure boundaries` section. The spec's `## Edge
cases` comment asked only for "the inputs and states most likely to be
mishandled", with no expected result. A planner could fill the criteria with
implementation steps and still pass every check, because nothing in the record
said what the user should see when an input failed.

The correction:

- The `spec` template gains `## Outcome` and `## Failure boundaries`, and its
  `## Edge cases` comment asks for the expected behavior at each limit.
- The `epic` and `task` templates gain `## Failure boundaries` and
  `## Edge cases`, and their `## Outcome` comment asks for the observable result.
- The `cf-plan` skill tells the planner to state the observable outcome for each
  record, to pair each edge case with its expected result, and to name trigger,
  expected result and evidence in each verifiable criterion.

### A field that already survived

The one-line `## Outcome` of an epic and a task needed no change. `codeflow
validate --docs` already refuses an open record created after the project
adopted the section when the line is missing (`outcome_present_uids` in
`.codeflow/project.toml`), and warns for an older open record. The audit's
change was to the comment wording only: it now asks for the observable result.

## Worked example: a brief, three records and one refusal

### The brief

> A customer import that meets a bad row stops with an error and loses the
> customers already in the system. Importing must never lose existing
> customers.

### What the records say

The user is a support agent who imports customer files. Each record keeps that
user and the result they see.

**Spec**

- Outcome: after this merges, a support agent can import a customer file and
  keep every existing customer when a row is bad.
- Failure boundaries: a row with no email stops the import, the caller sees the
  line number of the row, and the stored customers are unchanged.
- Edge cases: an empty file imports nothing and reports zero rows; importing
  the same file twice adds no duplicate customer.

**Epic**

- Outcome: after this merges, a support agent can import customer files without
  losing existing customers.
- Failure boundaries: if the import task fails midway, the agent sees which row
  failed and the previous customer list is still shown.
- Edge cases: a file with 100000 rows finishes or stops with a row number,
  never with a partial list.

**Task**

- Outcome: after this merges, a support agent sees an error naming the bad row
  and still finds every existing customer.
- Failure boundaries: a missing email stops the import and no customer is
  added or changed.
- Edge cases: a file with only a header row reports zero rows imported.
- AC-1 When a file contains a row with no email, the import shall exit non-zero,
  name the row number and leave the stored customers unchanged. Evidence: the
  test `failed_import_keeps_existing_customers`. (serves EPC-NNN AC-1)
  (journey)
- AC-2 When the file has only a header row, the import shall report zero rows
  and exit zero. Evidence: the test `header_only_file_imports_nothing`.

Each criterion names its trigger, its expected result and the evidence that
proves it. A list of steps ("add a parser", "add a transaction") would be design,
not acceptance.

### Negative example: a brief that names only a command

> Make `cargo test -p importer` pass.

This brief names a passing gate and leaves the user result unspecified. A
planner who drafts from it writes a task whose `## Outcome` has no line, since
there is no user to name. Running `codeflow validate --docs` refuses that record
with an error naming the `## Outcome` section.

Do not invent an outcome to satisfy the check. Ask the operator what the user
sees once the test passes, for example "which behavior does the failing test
protect, and who notices when it breaks?" The answer becomes the Outcome line,
and the passing test becomes the evidence of one criterion. If the operator says
the test is the only goal, record that as the stated outcome and ask for nothing
further. The gate is evidence toward a result, never the result.

## Project review notes

Core CodeFlow stays generic. A project that needs its own review concerns keeps
them in `.codeflow/review-notes.md`, which the project owns:

- `codeflow update` never overwrites or deletes it.
- Aim for 30 lines and stay under 50. Detail belongs in the project's own docs;
  the notes point to it.
- A project without the file works unchanged. Nothing creates it for you.
- When planning, read the file if it exists, and link each relevant check to
  the acceptance criterion it verifies.

Give every check a trigger, evidence and an owner, so a reviewer knows when it
applies, what proves it and whom to ask:

```
## Import keeps existing customers
- Trigger: a change under `src/import/`
- Evidence: `cargo test -p importer failed_import_keeps_existing_customers`
- Owner: the import maintainers
```

To add a check, append a section of that shape to the file and run
`codeflow update`. The existing text must read back unchanged. To retire a
check, delete its section.
