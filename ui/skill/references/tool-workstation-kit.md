# Workstation Kit

Sets up a computer for agents and checks the result.

- Terminal only. It often runs where no window exists yet.
- A step for a person stands in a frame and says what comes after it.
- Before anything changes: what will change, what cannot be taken back, one question.
- After an interruption it says what is done and goes on there.
- Uses layer 4: `assets/terminal.json`.

## Use cases

| Case | What the reader needs | Template | Example |
|---|---|---|---|
| Setup | What is done, what is running, what a person must do. | `terminal.txt` | `examples/kt-resume.txt` |
| Status | What runs now, and what needs a look. | `terminal.txt` | `examples/kt-doctor.txt` |
| Doctor | Checks whether this machine is still set up correctly. | `terminal.txt` | `examples/kt-doctor.txt` |
| Interrupted and resumed | The setup was interrupted. It continues where it stopped. | `terminal.txt` | `examples/kt-resume.txt` |
| Undo | Undoes a step. Shows what can be restored and what cannot, then asks. | `terminal.txt` | `examples/kt-undo.txt` |

## Not drawn yet

- **Windows.** The Kit runs on Mac and Ubuntu only.
