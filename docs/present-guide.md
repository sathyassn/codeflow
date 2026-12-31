# Reviewing with present

<!-- Guide layer. Reader: someone an agent has asked to review a present
     document, and the operator who starts one. Sources: docs/architecture/present.md,
     docs/capabilities.md (interactive-presentation-review), docs/cli.md,
     cf-present skill, crates/codeflow-cli/src/cmd/present.rs,
     crates/codeflow-present/web/src/chrome.tsx. -->

## Concept

A present session is a short-lived local review document that an agent writes
for you to read and comment on.

- The agent writes the content, and CodeFlow draws the page, its themes and the
  Comment tools.
- It is for the person an agent has asked to review a plan, a diff or a
  decision, and for the operator who starts the session.
- It is not durable documentation, a product UI or a standing server.
- A session stays private to your user account on your machine and closes
  itself after four idle hours.

## Architecture

Four parts take part in a review, and the record stays with CodeFlow on your
machine.

```text
agent session --- open, update ---> loopback service <--- page, review --- browser
      ^                                    |
      |                                    v
      +------- feedback, resolve ------ feedback ledger
```

Arrows show who sends what, and the ledger records the state of each review.

- **The agent session** writes one JSON document and opens it. Later it reads
  your submitted review and marks it addressed or dismissed.
- **The local loopback service** is one CodeFlow process per session, listening
  only on `127.0.0.1`. It validates the document, stores every revision and
  accepts your review. Host, Origin and session cookie checks protect it.
- **Your browser** is an isolated browser profile that CodeFlow launches for
  this one session. It never uses your everyday browser or its logins, and if
  it cannot launch one it stops instead of falling back to yours. Nothing the
  browser caches becomes part of the record.
- **The feedback ledger** is an append-only history kept outside the
  repository in owner-only state. Each submitted review moves from received to
  delivered, then to addressed or dismissed.
- Sessions belong to a Git repository, so linked worktrees of one repository
  share them.
- Nothing from a session is committed. An outcome worth keeping moves to its
  real task, spec, decision record or project doc.

The [present runtime architecture](architecture/present.md) covers the service,
state and platform rules in depth, and the
[command reference](cli.md) lists every flag.

## Technical

Every present command runs inside a Git working tree and acts on that
repository's sessions.

| Command | What it does |
|---|---|
| `codeflow present open <DOCUMENT>` | Validates the JSON document, starts the session's service, opens the isolated browser window and prints `opened <session-id>`. `--no-launch` starts the service and prints the bootstrap file to open instead |
| `codeflow present list` | Prints this repository's sessions as JSON |
| `codeflow present show <SESSION_ID>` | Reopens an active session, restarting its service if it stopped, and opens a window in its running browser or launches a new one. A closed session that holds an unsent draft opens again, and the agent sees a `session_reopened` event; for any other closed session it prints the session record. `--no-launch` prints where to open it |
| `codeflow present update <SESSION_ID> <DOCUMENT>` | Adds a validated, immutable revision to an active session |
| `codeflow present feedback <SESSION_ID>` | Delivers pending reviews as JSON lines to whoever runs it, usually the agent. `--follow` keeps delivering until the session closes |
| `codeflow present responses list <SESSION_ID>` | Lists stored events with their status without delivering them. `--revision`, `--form`, `--status` (`pending`, `delivered`, `acknowledged`) and `--kind` (`review`, `answer`, `amendment`, `reopen`, `tombstone`, `session_reopened`) combine with AND |
| `codeflow present ack <SESSION_ID> <EVENT_ID>` | Acknowledges a delivered event. Acknowledging again changes nothing |
| `codeflow present resolve <SESSION_ID> <EVENT_ID>` | Marks one delivered review as handled. Needs `--event-version <N>` and `--status addressed` or `--status dismissed` |
| `codeflow present history <SESSION_ID>` | Prints the session's full feedback history as JSON |
| `codeflow present reply <SESSION_ID> <EVENT_ID> [--note <NOTE_ID>] "text"` | Adds an agent reply to the rail; it is not delivered back to the agent |
| `codeflow present diff <SESSION_ID> --from N --to M` | Compares blocks and carries notes and answers to the target revision |
| `codeflow present check [SESSION_ID]` | Reports framing, anchor and form faults without a browser; exit 9 means faults. It also prints advisory warnings: `framing` for a version 1 stage without its title or caption, `entities` for shapes a reviewer can click that no entity names or for named parts inside `role="img"`, and one `version` line when a version 1 document has a framing warning or unnamed shapes. Warnings never fail the check, so it exits 0 when they are the only lines. `open` and `update` print the same warnings on stderr and proceed. `--file <FILE>` checks a document file instead of a session, and `--revision <N>` picks the revision |
| `codeflow present export <SESSION_ID> --out <FILE>` | Writes a self-contained, read-only HTML copy of the document. Notes, answers and replies require `--with-notes`. `--theme` takes `slate`, `graphite` or `sage`, or an alias: `editorial` (the default) is slate, `instrument` and `technical` are graphite, and `ink` is sage. `--mode` is `system` (default), `light` or `dark` |
| `codeflow present close <SESSION_ID>` | Ends the session and closes its browser window. Repeating it is safe |
| `codeflow present clear [SESSION_ID]` | Removes closed sessions older than `--older-than` (default `30d`). `--dry-run` lists what it would remove |

### Review a document

You review in the window CodeFlow opens, and your notes reach the agent only
when you submit them.

1. Wait for the agent to run `codeflow present open <document.json>`, or run it
   yourself.
   - Closing the window keeps the session. Reopen it with
     `codeflow present show <session-id>`: it opens a new window in the
     browser that is still running, or launches a new one. The isolated
     browser quits 15 seconds after its last window closes.
   - What you wrote and did not send is saved with the session as you type:
     notes with their pictures, the verdict, the summary and form answers. It comes back
     when you reopen the review, also after `codeflow present close`, after
     the agent's process ended, or after the computer slept. The page asks
     before the window closes only while something is not saved yet, and the
     notes rail says "Your draft is not saved yet." when a save fails, and
     "Pictures and form answers are not saved yet." while the page has not
     reached the service. One window at a time saves the draft and can send
     or end the review. A second window opened while the first is still in
     use only shows the review, and so does a duplicated tab. A window that another window took over turns
     read-only at its next change or when you click into it. Both say "This
     review is open in another window. You can go on here with Edit here."
     Once the writing window leaves, a read-only window with no diverging edits
     of its own refreshes from the saved draft and becomes editable on its own.
     What a read-only window shows stays there to read and copy, and nothing
     of it is saved or sent. **Edit here** makes that window the one that
     saves and loads the saved draft. Anything it showed and had not saved
     goes into a block "Not saved from this window", with a **Copy** button,
     removed notes still in Undo included; the block stays, also after a
     reload and after End review, until you close it. When the block
     cannot be saved, End review does not end: copy the text, or choose
     **End without this text**. A tab that holds an older copy than the saved
     draft says so and sends nothing; Edit here keeps its words in the block. When the draft cannot
     be saved, Submit review sends nothing and says so; press it again to try
     again. A review the
     service stored is taken out of the draft in the same step, so it never
     comes back to be sent twice.
   - `show --no-launch` prints the session's address.
   - When you are done, click **End review** in the header. It sends any
     queued notes, the summary and the verdict first, then ends the session
     and quits the browser, as `codeflow present close` does. It first waits
     for a form answer that is on its way. Its question names each form
     answer you entered and did not send, one still without a receipt, and
     one kept for a question that changed; Cancel keeps the review open.
     Submit review names an entered answer too.
2. Read the page from the top. On a wide screen, the left rail lists the
   sections.
3. Press `C` or click **Comment** to turn on Comment mode. The notes rail
   opens beside the document.
4. Pick what the note is about. Select words for a text note, click a figure
   part or another element for an element note, or drag a box for an area note.
   **Tools** in the rail offers **Add selected text**, **Pick element**,
   **Select area** and **Whole document** for the same choices.
5. Click the small floating marker that appears, write the note and click
   **Save note**, or press Cmd+Enter or Ctrl+Enter. Repeat for each point.
   A note you remove can come back with **Undo** until you send the review,
   also after a reload; each press brings back the last one removed.
6. Under **Verdict**, choose Approve, Approve with notes or Request changes.
   Request changes also needs the required change written in the box below.
7. Click **Submit review**. It stays disabled until you have saved at least one
   note.
8. The agent reads your review with `codeflow present feedback <session-id>`
   and, after acting on it, runs
   `codeflow present resolve <session-id> <event-id> --event-version <n> --status addressed`.

The rail reads "Review received" with an event id when you submit, and
"Review state changed." when the agent updates it. After a reload, the
**Earlier feedback** list shows that review as addressed or dismissed once the
agent has resolved it.

### Export or close a session

Export when someone needs a read-only copy, and close the session when the
review is over.

1. Find the session id with `codeflow present list`.
2. Export a copy with
   `codeflow present export <session-id> --out review.html`. Add
   `--mode dark` or `--theme graphite` if you want a different look. Without
   `--with-notes`, the copy holds the document only, without notes or review
   controls.
   The export is a review capture at a recorded time. The live session remains
   the handover surface. Open it once at the current revision before exporting
   HTML stages: a separate measuring host records their export heights at the
   content widths 360, 372.8, 480, 640, 768, 832 and 900px, independently of
   the review rail. The export selects the nearest measured width at or below
   the available column and retains that iframe width, leaving unused space
   beside it when necessary. This preserves measured geometry even for authored
   CSS that grows taller at wider widths. A stage without an eligible width,
   matching revision and rendering contract keeps
   its fallback height and says "height not measured at this width; open the
   session". A stylesheet or font change invalidates earlier measurements.

   Capture tools should wait for `html[data-cf-ready="true"]`. This signal
   means every stage frame loaded or reached its bounded failure timeout;
   failed frames show a visible notice. It does not mean all stages were
   measured. Check `[data-cf-stage-notice]` for limitations before relying
   on a capture. For a full-page browser screenshot, set the capture viewport
   height to the document's full scroll height without changing its width,
   then wait for fonts and two animation frames before taking the image.
   A frame's load event does not guarantee that its offscreen pixels have
   been composited. The browser checks use
   `crates/codeflow-present/web/scripts/export-capture.mjs` to prepare the
   viewport and inspect captured text pixels as well as geometry.

3. Close the session with `codeflow present close <session-id>`.
4. To reclaim space later, preview with `codeflow present clear --dry-run`,
   then run `codeflow present clear`.

CodeFlow also removes old closed sessions by itself, by the limits under
`[retention]` in `.codeflow/present/config.toml`. It never removes a closed
review that holds a review or an answer the agent has not fetched, or a draft
you have not sent. When the limits are passed all the same, it names each
review it keeps and why. When the project's review folder is full to the
last byte, opening a review again or delivering its feedback can fail, and a
review can be printed twice; fetch the feedback of the reviews it names with
`codeflow present feedback <session-id>`, then free space with
`codeflow present clear` or raise the limits.

Each command reports its result:

- Export prints `exported <file>`.
- Close prints `closed <session-id>`, and the review window goes away.
- Clear prints `would remove` or `removed` for each session it selects.
