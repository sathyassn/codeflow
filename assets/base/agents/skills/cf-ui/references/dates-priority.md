# Due dates, priority, queue, people

## Dates

One chip, always at the end of a row or in the same corner of a card.

| `data-due` | Text | When |
|---|---|---|
| `overdue` | 4 days overdue | the day has passed and it is not done |
| `today` | due today, or the hour | today |
| `soon` | in 3 days | within seven days |
| `later` | 15 Jan | after that |
| `none` | no date | nobody set one. Say it, do not leave it out |

```html
<span class="cfc-date" data-due="soon">in 3 days</span>
```

- The **date strip** (`cfc-strip`) has six blocks: overdue, today, this week, next week, later, no date. Each block filters the list below it: `data-cf-filter` names the list. The number on a block is the number of rows it shows. The check refuses a block without a list.
- **A target is agreed, a forecast is computed.** Show both under their names, and the gap: "6 days after the target". Never move a target by yourself.
- A task past its own estimate is not overdue. It says "Estimate: 3 days past".
- A computed day says so. A day nobody agreed to is no due date.

## Priority

One field, for a task or an epic: Critical, High, Normal, Low. Without a value it reads "No priority".

```html
<span class="cfc-pri" data-v="high" title="Priority: high">High</span>
```

- It is a filter, a group and a sort of a list. The row carries `data-pri`, 4 for critical down to 0 for none.
- The menu "Priority" shows all five values. A value without a task is dimmed. In every other filter a value without a result is left out.
- In a narrow list the priority stays for High and Critical.

## Queue

The queue has no priority of its own. It gives the place in line.

```html
<span class="cfc-place" title="Place in the queue: 3">#3</span>
```

- A list sorts by it. A task without a place says "Not in the queue" where the page speaks about the queue.
- The page of a task says the reason for the place in one line: "3 tasks wait for this one".

## People on tasks

Optional. A repository switches it on. Then a task or epic may carry a handle, and the page shows:

- the initials in a round mark (`cfc-who`) with the handle as its title,
- a filter "Assigned to me" as the quick choice, and "Assignee" as a menu with a count for each and "Unassigned".

Without it the page shows the **role** that has the task: "Lead of the Ferry site". Say to a repository that is public: a handle in a record stays in its history. See the part `people` in `components.md`.
