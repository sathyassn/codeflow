// Board and list: the same tasks as cards in columns, or as rows.
import { useId } from 'react';
import { isOnMain, PRIORITIES, taskKey } from '../../board/index.js';
import type { DueView, PriorityValue, ShownState, TaskView } from '../../board/index.js';
import { OpenTitle } from './cards.js';
import { cx, Priority, QueuePlace, safeState, SourceMark, StateSign, type PartProps } from './marks.js';
import { DueDate, EmptyState } from './surfaces.js';
import { groupTasks, hasProjects, sortTasks, type GroupBy, type SortBy, type SortDirection } from './tasks.js';

interface WorkProps extends PartProps {
  /** The tasks of one board, or of several boards that were each read with their project. */
  tasks: readonly TaskView[];
  /** Not needed any more: each task carries the time of its own board, and that time wins. */
  asOf?: string;
  /** Place in the queue for each `taskKey`: "project/TSK-102", or the id alone for a board without a project. A task without a place is not in the queue. */
  places?: Record<string, number>;
  /** A card or a row opens its task. */
  onOpen?: (task: TaskView) => void;
  /** Text when there is no task. */
  emptyText?: string;
}

const initials = (name: string) => name.split(/[\s-]+/).filter(Boolean).map((w) => w.charAt(0).toUpperCase()).join('').slice(0, 2);

function People({ people }: { people: string[] | null }) {
  if (people === null) return null;
  if (people.length === 0) return <span className="cfc-quiet">Unassigned</span>;
  return <>{people.map((name) => <span className="cfc-who" key={name} title={name}><span aria-hidden="true">{initials(name)}</span><span className="cfc-vh">{name}</span></span>)}</>;
}

function Waiting({ task }: { task: TaskView }) {
  if (task.blockers.length > 0) return <small>{task.blockers[0]}</small>;
  if (task.waitingFor.length > 0) return <small>{`Waiting for ${task.waitingFor.join(', ')}`}</small>;
  return null;
}

export interface TaskBoardProps extends WorkProps {
  groupBy?: GroupBy;
  /**
   * The count of each column as the data gives it, by the key of the group: a state key, a priority, an epic or a project.
   * A column with a number here shows it and does not count its cards. Without it the column shows how many cards it holds.
   */
  counts?: Record<string, number>;
}

export function TaskBoard({ tasks, groupBy = 'state', counts, asOf, places, onOpen, emptyText = 'No task matches the filters.', className, id }: TaskBoardProps) {
  const base = useId();
  if (tasks.length === 0) return <EmptyState id={id} className={className} title="No tasks" text={emptyText} />;
  const groups = groupTasks(tasks, groupBy), named = hasProjects(tasks);
  return (
    <div id={id} className={cx('cfc-board', className)} data-group={groupBy} style={{ ['--cols' as string]: groups.length }}>
      {groups.map((g, i) => {
        // The number, not the key: a project name can hold a space, and an id must not.
        const head = `${base}-${i}`;
        return (
          <section className="cfc-column" key={g.key} aria-labelledby={head}>
            <h3 id={head}>
              {g.mark ? <i className="cfc-mark" data-state={g.mark} aria-hidden="true" /> : null}
              {g.label}
              <span className="cfc-count">{counts?.[g.key] ?? g.tasks.length}</span>
            </h3>
            {g.tasks.length === 0 ? <p className="cfc-quiet cfc-column-e">No tasks</p> : null}
            {g.tasks.map((t) => <TaskCard key={taskKey(t)} task={t} asOf={t.asOf || asOf || ''} place={places?.[taskKey(t)]} named={named} onOpen={onOpen} />)}
          </section>
        );
      })}
    </div>
  );
}

function TaskCard({ task, asOf, place, named, onOpen }: { task: TaskView; asOf: string; place?: number; named: boolean; onOpen?: (task: TaskView) => void }) {
  const state = safeState(task.state);
  const body = (
    <>
      <b>{task.title}</b>
      <Waiting task={task} />
      <span className="cfc-task-f">
        {named ? <span className="cfc-quiet">{task.project ?? 'No project'}</span> : null}
        <span className="cfc-mono">{task.id}</span>
        <Priority value={task.priority} />
        {place !== undefined ? <QueuePlace place={place} /> : null}
        <StateSign state={state} />
        <People people={task.people} />
        <DueDate due={task.due} asOf={asOf} done={isOnMain(state.key)} />
      </span>
    </>
  );
  if (onOpen) return <button type="button" className="cfc-task" data-state={state.key} onClick={() => onOpen(task)}>{body}</button>;
  return <article className="cfc-task" data-state={state.key}>{body}</article>;
}

export interface QueueRowProps extends PartProps {
  /** 1 is the first place. `null`: not in the queue. */
  place: number | null;
  title: string;
  /** The id of the entry, or of its task. */
  entryId?: string;
  /** `null` shows "No project". Leave it out where the list is of one project. */
  project?: string | null;
  /** From `taskViews` for an entry with a task, from `readFleetStates` for an entry without one. */
  state: ShownState;
  priority?: PriorityValue;
  /** Leave it out while the queue holds no due date. `null` shows "No due date". */
  due?: DueView | null;
  /** ISO time the days are counted from. */
  asOf: string;
  /** `null`: no names are shown. */
  people?: string[] | null;
  href?: string;
  onOpen?: () => void;
}

/** One entry of the queue, with or without a task of a board: place, title, project, state, priority, due date. */
export function QueueRow({ place, title, entryId, project, state, priority, due, asOf, people = null, href, onOpen, className, id }: QueueRowProps) {
  const safe = safeState(state), where = [project === null ? 'No project' : project, entryId].filter(Boolean).join(', ');
  return (
    <div id={id} className={cx('cfc-item', 'cfc-entry', className)} data-state={safe.key}>
      <QueuePlace place={place} />
      <span className="cfc-grow">
        <b><OpenTitle label={title} href={href} onOpen={onOpen} /></b>
        {where ? <small>{where}</small> : null}
      </span>
      {/* What somebody wrote is no state. It stands under the word Reported with who wrote it, the run and the time, and the stored value after it. */}
      {safe.source.kind === 'reported' ? (
        <>
          <SourceMark source={safe.source} />
          {safe.reasons[0] ? <small className="cfc-quiet">{safe.reasons[0].detail}</small> : null}
        </>
      ) : (
        <StateSign state={safe} showReason />
      )}
      {priority !== undefined ? <Priority value={priority} /> : null}
      {due !== undefined ? <DueDate due={due} asOf={asOf} done={isOnMain(safe.key)} /> : null}
      <People people={people} />
    </div>
  );
}

export interface TaskListProps extends WorkProps {
  sortBy?: SortBy;
  sortDirection?: SortDirection;
  /** A column head becomes a button that asks for this order. */
  onSort?: (sortBy: SortBy, sortDirection: SortDirection) => void;
  /** The name of the list for a screen reader. */
  label?: string;
}

const COLUMNS: { key: SortBy | null; label: string }[] = [
  { key: 'title', label: 'Task' },
  { key: 'state', label: 'State' },
  { key: 'priority', label: 'Priority' },
  { key: 'place', label: 'Queue' },
  { key: 'due', label: 'Due date' },
  { key: null, label: 'Assignee' },
];

export function TaskList({ tasks, sortBy = 'id', sortDirection = 'ascending', onSort, asOf, places, onOpen, emptyText = 'No task matches the filters.', label = 'Tasks', className, id }: TaskListProps) {
  if (tasks.length === 0) return <EmptyState id={id} className={className} title="No tasks" text={emptyText} />;
  const rows = sortTasks(tasks, sortBy, sortDirection, places), named = hasProjects(tasks);
  return (
    <div id={id} className={cx('cfc-rows', className)} role="group" aria-label={label}>
      <div className="cfc-hd">
        {COLUMNS.map((c) => {
          if (c.key === null || !onSort) return <span key={c.label}>{c.label}</span>;
          const key = c.key, on = sortBy === key, next: SortDirection = on && sortDirection === 'ascending' ? 'descending' : 'ascending';
          return (
            <button type="button" key={c.label} data-sort={on ? sortDirection : undefined} aria-label={on ? `${c.label}, sorted ${sortDirection}. Sort ${next}` : `Sort by ${c.label}`} onClick={() => onSort(key, next)}>
              {c.label}
            </button>
          );
        })}
      </div>
      <ul className="cfc-rows-l">
        {rows.map((t) => {
          const state = safeState(t.state), key = taskKey(t);
          return (
            <li className="cfc-tr" key={key} data-state={state.key} data-pri={PRIORITIES[t.priority].rank}>
              <span>
                {onOpen ? <button type="button" className="cfc-open cfc-t" onClick={() => onOpen(t)}>{t.title}</button> : <span className="cfc-t">{t.title}</span>}
                <small>{named ? `${t.project ?? 'No project'}, ${t.id}` : t.id}</small>
              </span>
              <StateSign state={state} />
              <Priority value={t.priority} />
              {places?.[key] !== undefined ? <QueuePlace place={places[key] ?? null} /> : <span className="cfc-quiet" />}
              <DueDate due={t.due} asOf={t.asOf || asOf || ''} done={isOnMain(state.key)} />
              <span><People people={t.people} /></span>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
