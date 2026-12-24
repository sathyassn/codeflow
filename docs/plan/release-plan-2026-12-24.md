# What comes in CodeFlow 4.3.0, 4.4.0 and 4.5.0

As of 23 December 2026. This page says what the next three releases bring, why
that helps you, when each is planned, and what could move a day. Every day is an
estimate. The published release and its notes are what counts.

| Version | Planned day | In one line |
|---|---|---|
| 4.3.0 | 29 December 2026 | Tasks as a board, release notes in plain words, lighter rules about form |
| 4.4.0 | 3 January 2027 | A merged task whose record is still open is no longer forgotten |
| 4.5.0 | 7 January 2027 | One branching rule that the checks know, documentation in a new look |

Version 4.2.0 comes before them. Its content stands in the
[changelog](../../CHANGELOG.md).

## What every release has to prove first

1. A reader who did not write the change has read it. Material faults are
   repaired, and the repair is checked.
2. The full test has passed on exactly the version that is merged.
3. On that merged commit the full run on Linux and Windows and a dry run of the
   publication have passed.
4. A person sets the release tag on that commit. An agent never does.
5. After the publication, the download is installed in an empty repository.

The rules behind this list are in [Releasing](../releasing.md). A part that is
not finished in time does not hold up a release. It moves to the next one.

## 4.3.0, planned for 29 December 2026

### What comes

| What comes | Why it helps you |
|---|---|
| **A board and a list of your tasks,** made from the task records in your repository, with filters for feature, milestone, state and person ([TSK-1741](../../project-management/tasks/TSK-1741.md), [TSK-1742](../../project-management/tasks/TSK-1742.md)) | You see what is ready, in progress or blocked without reading files. The page works offline |
| **What changed between two days** ([TSK-1743](../../project-management/tasks/TSK-1743.md)) | You see which tasks moved, appeared or went away |
| **Move a card or write a note on the board** ([TSK-1744](../../project-management/tasks/TSK-1744.md)) | The page saves a file. You give it to your agent, which makes the change in the task records in one commit |
| **Release notes in plain words,** with the old changelog kept unchanged in an archive | You read in a few lines what a version changes for you |
| **Lighter rules about form.** The length of a commit message, the branch name, the sections of a pull request and the planning order give a warning | Your work goes on. Wrong commit types, secrets and pushes to protected branches are still refused |
| **One review, one repair, one check of the repair** | A review has a clear end. Faults in privacy or security, and lost data, still hold a merge |
| **An expired review date of a dependency exception gives a warning** and names the command that opens a task | A date on its own no longer stops all merges. A new weakness still does |
| **One set of words for the state of a task,** such as "In progress" and "Merged, not closed" | Every screen says the same thing for the same state |
| **A faster session start** in repositories with many task records | You wait seconds less each time a session starts |
| **A review page that keeps your notes** when the connection breaks or the page is loaded again | No typed text is lost, and no note is stored twice |
| **The branching rule in words:** work starts from the latest `main`, and only a feature has a shared branch | There is one answer to the question where a branch starts |
| **A shared design package** for pages that CodeFlow makes | Colors, sizes and parts come from one place, in light and dark |
| **`codeflow test` repeats failed targets** in every progress line | You see a failure at once, and can stop a long run early |

These five are planned for 4.3.0 as well, but most of them are not built yet.
One that is not on `main` on 28 December comes with 4.4.0:

| What comes | Why it helps you |
|---|---|
| **Clearer refusals of the guard** when a command holds program text (part of [TSK-1621](../../project-management/tasks/TSK-1621.md)) | The message names the way that works |
| **A check of new release notes** in `codeflow ci`. It is off until you turn it on | A pull request shows a missing or unclear note before the release |
| **A changelog from the first day** in a new project | You start with the right form. An existing file is never touched |
| **A version and a changelog for each part** of a repository | Users of one part do not have to read about the others |
| **Common rules for tests:** long hosted tests run at night, a time limit is at least twice the longest measured time, and no test judges by the stopwatch | You wait less after a merge, and a slow machine causes fewer false failures |

### What it depends on

- The rewritten changelog needs the changed release tool on `main` first,
  because the tool that is there refuses an archive.
- The board page needs the exported board data and the design package.
- Moving a card needs the board page.
- A version for each part needs the check of new release notes.

### What has to be proven

- Board and list show the same tasks under every filter, and two exports of the
  same state are identical, byte for byte.
- A file from an outdated board changes nothing.
- The archive equals the old changelog, byte for byte.
- Each lighter rule warns, and each rule named above as still refusing refuses.
- Under a broken connection a note is stored once, and no typed word is lost.

### What would make the day wrong

- The first tests of the lighter rules find a large fault. Several other parts
  are tested together with them.
- The board page needs a second repair. It then moves to 4.4.0 with the notes
  and moves on it. The export of the data can still go out.
- The full test or the dry run fails on the merged commit. The repair needs a
  new review and a new full test, which moves the day by at least one.

## 4.4.0, planned for 3 January 2027

### What comes

| What comes | Why it helps you |
|---|---|
| **A warning when a change is merged while its task is still open** | The task list stays true. The warning names the task and the command that closes it |
| **A list of merged tasks whose record is still open,** from `codeflow doctor` | You find forgotten records with one command |
| **A new state, "Replaced",** for a task that another one took over | Nobody starts work that is no longer wanted |
| The parts from the second table above that missed 4.3.0 | As described there |

If you land one task in several pull requests, nothing changes for you except
the warning, which stays until the task is closed.

### What it depends on

- 4.3.0 is published.
- The new state needs a second version of the board format. A program that reads
  the exported board must accept that version before you update.

### What has to be proven

- A ready pull request whose task is open passes and shows the warning.
- The other checks of task records refuse what they refused before.
- Closing a task still needs its proof.
- A program that reads the board shows a replaced task correctly.

### What would make the day wrong

- 4.3.0 is late.
- No reader for the second board format is ready. The new state then waits for
  4.5.0, and the rest goes out on its day.

## 4.5.0, planned for 7 January 2027

### What comes

| What comes | Why it helps you |
|---|---|
| **A warning when work starts from another task's branch.** One release later this start is refused | You learn of the problem before it causes a conflict |
| **Checks that read the newest shared branch** ([TSK-416](../../project-management/tasks/TSK-416.md)) | An outdated local copy no longer decides whether your push passes |
| **A clean merge of `main` keeps its review** ([TSK-1434](../../project-management/tasks/TSK-1434.md)), and a merge repaired by hand reopens only its difference ([TSK-1435](../../project-management/tasks/TSK-1435.md)) | You do not review the same work twice |
| **A feature reaches `main` once, complete** ([TSK-1437](../../project-management/tasks/TSK-1437.md)). An open task in it gives a warning | `main` holds no half features by accident |
| **Clearer planning changes:** a criterion that is added, removed, reworded or moved to another feature is named ([TSK-1061](../../project-management/tasks/TSK-1061.md), [TSK-1158](../../project-management/tasks/TSK-1158.md)) | A goal cannot disappear unnoticed |
| **A test setting for each target branch** in `codeflow integrate` | Landing on a shared branch runs the matching tests. The full test runs once, before `main` |
| **Documentation and presentations in one new look,** with the same menu and top bar ([TSK-1160](../../project-management/tasks/TSK-1160.md)) | Pages are easier to read on a phone, with the keyboard, in light and in dark |
| **Fewer false refusals of the guard,** the rest of [TSK-1621](../../project-management/tasks/TSK-1621.md) that is ready by then | Harmless commands stop less often |

### What it depends on

- 4.4.0 is published. The branching checks change the same files.
- The planning and merge checks are on `main` before the check that lets a
  feature pass once and complete, because it is built on them.
- The new look needs the design package from 4.3.0.

### What has to be proven

- Starting from another task's branch still works and prints the warning.
- A clean merge passes, and a changed one asks for a review.
- With the new test setting, `main` still gets the full test, even when the
  setting names `main`. Without the setting nothing changes.
- Each kind of page is compared with the design in a real browser.

### What would make the day wrong

- 4.4.0 is late. The branching checks are tested only after it is published.
- The check for complete features takes longer than its three planned days.
- More is left of the false refusals than fits. What is not ready moves on.

## After 4.5.0

- **5.0.0** refuses a start from another task's branch. That is a breaking
  change. It has no day yet.
- **No day is planned** for stricter code checks and for work that is passed
  between agents. A new strict check first has to name a real fault that it
  would have caught.
- **Older versions get no repairs.** Releases come only from the newest `main`
  ([why](../releasing.md#why-there-is-no-maintenance-branch)).

## Known limits you may notice

| What you notice | What to do, and when it changes |
|---|---|
| **A push runs no tests.** Since 4.1.0 it runs only `codeflow ci` and, where you use it, the check before a release. Some pages, among them [Troubleshooting](../troubleshooting.md), still say that quick targets run | Run `codeflow test` yourself. The pages are corrected with the common rules for tests |
| **The guard sometimes refuses a harmless command,** mostly one that holds program text or a value the shell fills in | Follow the way the message names. Fewer cases with 4.3.0 and 4.5.0 |
| **A long test run names a failed target only once,** when it ends | Read the earlier lines of the output. Better with 4.3.0 |
| **A session starts slowly** in a repository with hundreds of task records. In this one it took about 20 seconds | Faster with 4.3.0 |
| **An upgrade needs two pull requests:** first the version, then the new files and settings | Follow the order in the [adoption guide](../adoption.md). Until the second is in, the new version works with your old rules |
| **An update keeps the values you set.** If your settings refuse a rule of form today, they still refuse after 4.3.0 | Change the value in `.codeflow/policy.json` yourself |
| **Your own script for dependency exceptions is yours.** An update does not change how it treats an expired date | Change the script if you want a warning there too |
| **`codeflow integrate` runs the full test for every landing** | A setting for each branch comes with 4.5.0 |
| **On a public GitHub repository the policy check may not run.** Since 2 December 2026 GitHub blocks its trigger, `pull_request_target`, [by default](https://github.blog/changelog/2026-11-02-pull_request_target-blocked-by-default-december-2). A pull request that needs the check then cannot merge | An administrator allows this event in the Actions policies of the repository, for `codeflow-policy.yml` alone |
| **At the minimal tier `codeflow task new` can give a number that is already used,** because it does not ask the shared list of numbers there | Look at your existing records first. The repair has no day yet |
| **The board cannot set a card to "Done" by hand** | Close the task with its proof. This is on purpose |
| **On native Windows there is less protection** than on macOS and Linux | See [the comparison](../harness-posture.md) |

## Not planned yet: local copies of a repository

An agent may not make a local copy (`git clone`) of the repository it works in.
A second work folder (`git worktree`) does the same job today, so this has no
day. The work starts when a recorded case shows that a second work folder was
not enough. These cases are kept for that day.

- **Aim:** a copy of the repository in which the agent works, and of nothing else.
- **Off by default.** Only a setting on the merged `main` turns it on.
- **What the guard cannot decide, it refuses.**
- **The one allowed form,** alone on its line:
  `git clone --no-local --template= <source> <target>`

| # | Case | Result |
|---|---|---|
| 1 | Setting on, source written out in full, new folder in the session's scratch space | Allowed |
| 2 | Setting missing, empty, unreadable, or only on a branch | Refused |
| 3 | The source is another repository on the computer | Refused |
| 4 | The source is relative, holds `~`, `..`, a variable or a substitution, or is an address, `file://` or a bundle | Refused |
| 5 | A link on the way to the source leads to another repository. The resolved place counts, not the text | Refused |
| 6 | A parent folder of the target is a link that leads out of the scratch space | Refused |
| 7 | The target exists already, even as an empty folder or a link | Refused |
| 8 | The target lies in a repository, a `.git` folder, a work folder, or a folder with rules or hooks | Refused |
| 9 | Shared files: without `--no-local`, or with `--local`, `--shared`, `--reference` or `--dissociate` | Refused |
| 10 | After an allowed copy no file is the same file on disk as one of the source, and the copy borrows no objects | Proven on disk |
| 11 | After an allowed copy: commit, clean up and change settings in the copy | The source stays the same, byte for byte |
| 12 | Any other option, such as `--config`, `--upload-pack`, `--separate-git-dir`, `--recurse-submodules`, `--bare` or `--mirror` | Refused |
| 13 | The environment holds a `GIT_` variable that changes the copy, such as `GIT_DIR` or `GIT_CONFIG_*` | Refused |
| 14 | The user's or the system's settings change the source address, the hook folder or a filter program, or add submodules | Refused |
| 15 | Only a sign-in helper is configured. A copy on the same computer starts none | Allowed; a test proves that the helper did not run |
| 16 | A second command, a pipe, a redirection or `&` on the same line | Refused |
| 17 | A push from the copy back to the source or to a server | Refused, or judged by the rules of the target; never freer |
| 18 | The source borrows objects from another folder | Refused before Git starts |

The setting would work only where the sandbox refuses writes outside the scratch
space and the session's own work folder. The guards protect against mistakes and
are no hard boundary; [the security policy](../SECURITY.md) says so.
