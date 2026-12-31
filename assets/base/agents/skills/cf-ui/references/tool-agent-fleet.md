# Agent Fleet

Shows and steers what all agents do. It is the one tool a person keeps open all day.

- Places in this order: Home, Reports, Work, Repositories, Agents, Scheduled jobs, Health. On a phone: Home, Reports, Work, More.
- Work answers four questions in this order: where are we, how fast, what is due, which tasks.
- Work, summary, dates and lists are the shared views. Agents, scheduled jobs and health belong to Agent Fleet.
- "Needs you" and "Your requests" stand side by side on Home.
- A team keeps its fleet in a private repository of its own; Agent Fleet itself holds invented data only.

## Use cases

| Case | What the reader needs | Template |
|---|---|---|
| Home | Shows what happened, what waits for you and what you asked for. | `home` |
| Reports | What happened since the last visit, for all projects. | `report` |
| Work of the whole fleet | The four questions of the work, for all repositories at once. | `board` |
| Your requests | Lists what you asked for. A request closes only with proof or a written decision. | `home` |
| One repository | Shows one repository on one page. The Work part is the same view as in CodeFlow. | `repository` |
| Agents | Shows who works on what and for how long. | `report` |
| Scheduled jobs | Shows the scheduled jobs, what needs a look and what runs next. | `health` |
| Health | Shows whether the systems behind the fleet work. Problems come first. | `health` |
| A session and its messages | Shows what a session does now and its messages. Long output is collapsed. | `session` |
| First start, nothing in it | The first start, when nothing is set up. Shows the next step. | `state` |
| Creating a fleet | Creates a fleet in four steps. Nothing starts before the last step. | `create` |
| Roles and rights | Shows which role may do what. | `compare` |
| An error | Shows what failed, what still works and what to try. | `state` |
| Offline | No connection. The last state stays, with its age. | `state` |
| Old data | One source could not be read. Its last state stays and is marked old. | `state` |
| No right to see it | The reader has no access. Shows why and who can give it. | `state` |
| Phone | The same answers in the hand, one column. | `home` |
| Appearance | Choose theme, size and density, see it at once. |  |

## Not drawn yet

- **Several people in one fleet.** Who somebody is cannot be proven yet. It has no date.
