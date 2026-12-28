# Agent Fleet

Shows and steers what all agents do. It is the one tool a person keeps open all day.

- Places in this order: Home, Reports, Work, Repositories, Agents, Scheduled jobs, Health. On a phone: Home, Reports, Work, More.
- Work answers four questions in this order: where are we, how fast, what is due, which tasks.
- Work, summary, dates and lists are the shared views. Agents, scheduled jobs and health belong to Agent Fleet.
- "Needs you" and "Your requests" stand side by side on Home.
- A team keeps its fleet in a private repository of its own; Agent Fleet itself holds invented data only.

## Use cases

| Case | What the reader needs | Template | Example |
|---|---|---|---|
| Home | Shows what happened, what waits for you and what you asked for. | `home` | `examples/fl-home.html` |
| Reports | What happened since the last visit, for all projects. | `report` | `examples/fl-home.html` |
| Work of the whole fleet | The four questions of the work, for all repositories at once. | `board` | `examples/cf-board.html` |
| Your requests | Lists what you asked for. A request closes only with proof or a written decision. | `home` | `examples/fl-asks.html` |
| One repository | Shows one repository on one page. The Work part is the same view as in CodeFlow. | `repository` | `examples/fl-repo.html` |
| Agents | Shows who works on what and for how long. | `report` | `examples/fl-agents.html` |
| Scheduled jobs | Shows the scheduled jobs, what needs a look and what runs next. | `health` | `examples/fl-jobs.html` |
| Health | Shows whether the systems behind the fleet work. Problems come first. | `health` | `examples/fl-health.html` |
| A session and its messages | Shows what a session does now and its messages. Long output is collapsed. | `session` | `examples/fl-session.html` |
| First start, nothing in it | The first start, when nothing is set up. Shows the next step. | `state` | `examples/fl-first.html` |
| Creating a fleet | Creates a fleet in four steps. Nothing starts before the last step. | `create` | `examples/fl-create.html` |
| Roles and rights | Shows which role may do what. | `compare` | `examples/fl-roles.html` |
| An error | Shows what failed, what still works and what to try. | `state` | `examples/fl-error.html` |
| Offline | No connection. The last state stays, with its age. | `state` | `examples/fl-offline.html` |
| Old data | One source could not be read. Its last state stays and is marked old. | `state` | `examples/fl-stale.html` |
| No right to see it | The reader has no access. Shows why and who can give it. | `state` | `examples/fl-noright.html` |
| Phone | The same answers in the hand, one column. | `home` | `examples/fl-home.html` |
| Appearance | Choose theme, size and density, see it at once. |  | `examples/parts.html` |

## Not drawn yet

- **Several people in one fleet.** Who somebody is cannot be proven yet. It has no date.
