// Filter, sort and group for a list of tasks. The board and the list use these, and a caller with its own layout can too.
import { PRIORITIES, STATE_ORDER, STATES, taskKey } from '../../board/index.js';
import type { PriorityValue, StateKey, TaskView } from '../../board/index.js';
import { safeState } from './marks.js';

export interface FilterOption {
  value: string;
  label: string;
  /** Tasks with this value, before any filter. */
  count: number;
}

export interface FilterGroup {
  key: string;
  label: string;
  options: FilterOption[];
}

/** Chosen values for each group key. A group without a value filters nothing. */
export type Chosen = Record<string, string[]>;

export type GroupBy = 'state' | 'priority' | 'epic' | 'project';
export type SortBy = 'id' | 'title' | 'state' | 'priority' | 'due' | 'place';
export type SortDirection = 'ascending' | 'descending';

export interface TaskGroup {
  key: string;
  label: string;
  /** The state mark of the group, when it is grouped by state. */
  mark: string | null;
  tasks: TaskView[];
}

const PRIORITY_ORDER: PriorityValue[] = ['critical', 'high', 'normal', 'low', 'none', 'unknown'];
/** Columns of a board from left to right. A key that is not named here follows in the order of states.json. */
const WORK_ORDER: StateKey[] = ['to-do', 'on-hold', 'in-progress', 'needs-review', 'ready-to-merge', 'merged', 'done', 'done-merge-not-recorded', 'unknown', 'cancelled'];
const BOARD_ORDER: StateKey[] = [...WORK_ORDER, ...STATE_ORDER.filter((k) => !WORK_ORDER.includes(k))];
/** A board always shows these columns, also when they are empty. */
const ALWAYS: StateKey[] = ['to-do', 'in-progress', 'needs-review', 'ready-to-merge', 'done'];

const stateKey = (t: TaskView): StateKey => safeState(t.state).key;
/** By id, and for the same id by project: two projects can both have a TSK-102. */
const byId = (a: TaskView, b: TaskView) => a.id.localeCompare(b.id, 'en', { numeric: true }) || (a.project ?? '').localeCompare(b.project ?? '', 'en');
/** The epic of a task among the tasks of all projects. */
const epicKey = (t: TaskView): string => (t.epic && t.project ? `${t.project}/${t.epic}` : (t.epic ?? ''));
/** True when the tasks come from more than one project. Then a card, a row and a filter name the project. */
export const hasProjects = (tasks: readonly TaskView[]): boolean => new Set(tasks.map((t) => t.project ?? '')).size > 1;

function valueOf(task: TaskView, group: string): string[] {
  if (group === 'state') return [stateKey(task)];
  if (group === 'priority') return [task.priority];
  if (group === 'epic') return [epicKey(task)];
  if (group === 'project') return [task.project ?? ''];
  if (group === 'people') return task.people === null ? [] : task.people.length ? task.people : [''];
  return [];
}

/**
 * The filter groups that a list of tasks can use: state, priority, epic, and assignee when the repository shows names.
 * A priority without a task stays in its group with the count 0. Other values without a task are left out.
 */
export function filterGroupsOf(tasks: readonly TaskView[]): FilterGroup[] {
  const count = (group: string, value: string) => tasks.filter((t) => valueOf(t, group).includes(value)).length;
  const states = STATE_ORDER.map((k) => ({ value: k, label: STATES[k].label, count: count('state', k) })).filter((o) => o.count > 0);
  const priorities = PRIORITY_ORDER.map((p) => ({ value: p, label: PRIORITIES[p].label, count: count('priority', p) })).filter((o) => o.value !== 'unknown' || o.count > 0);
  const epicIds = [...new Set(tasks.map(epicKey))].sort((a, b) => a.localeCompare(b, 'en', { numeric: true }));
  const epics = epicIds.map((e) => ({ value: e, label: e || 'No epic', count: count('epic', e) }));
  const groups: FilterGroup[] = [];
  if (hasProjects(tasks)) {
    const projects = [...new Set(tasks.map((t) => t.project ?? ''))].sort((a, b) => a.localeCompare(b, 'en'));
    groups.push({ key: 'project', label: 'Project', options: projects.map((p) => ({ value: p, label: p || 'No project', count: count('project', p) })) });
  }
  groups.push({ key: 'state', label: 'State', options: states }, { key: 'priority', label: 'Priority', options: priorities });
  if (epics.length > 1) groups.push({ key: 'epic', label: 'Epic', options: epics });
  if (tasks.some((t) => t.people !== null)) {
    const names = [...new Set(tasks.flatMap((t) => valueOf(t, 'people')))].sort((a, b) => a.localeCompare(b, 'en'));
    groups.push({ key: 'people', label: 'Assignee', options: names.map((n) => ({ value: n, label: n || 'Unassigned', count: count('people', n) })) });
  }
  return groups;
}

/**
 * Values add up inside one group and narrow between groups.
 * A cancelled task is shown only when the state filter names "cancelled".
 */
export function applyFilters(tasks: readonly TaskView[], chosen: Chosen): TaskView[] {
  const active = Object.entries(chosen).filter(([, values]) => values.length > 0);
  const wantsCancelled = chosen.state?.includes('cancelled') === true;
  return tasks.filter((t) => {
    if (stateKey(t) === 'cancelled' && !wantsCancelled) return false;
    return active.every(([group, values]) => valueOf(t, group).some((v) => values.includes(v)));
  });
}

/** How many tasks a list shows without any filter: all except the cancelled ones. */
export const shownTotal = (tasks: readonly TaskView[]): number => applyFilters(tasks, {}).length;

export function sortTasks(tasks: readonly TaskView[], sortBy: SortBy = 'id', direction: SortDirection = 'ascending', places: Record<string, number> = {}): TaskView[] {
  const rank = (t: TaskView): number | string => {
    if (sortBy === 'title') return t.title.toLowerCase();
    if (sortBy === 'state') return BOARD_ORDER.indexOf(stateKey(t));
    // Ascending by priority starts with the highest one, as a reader expects from "sort by priority".
    if (sortBy === 'priority') return -PRIORITIES[t.priority].rank;
    if (sortBy === 'due') return t.due?.date ?? '9999-99-99';
    if (sortBy === 'place') return places[taskKey(t)] ?? Number.MAX_SAFE_INTEGER;
    return 0;
  };
  const sign = direction === 'descending' ? -1 : 1;
  return [...tasks].sort((a, b) => {
    const x = rank(a), y = rank(b);
    const first = typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y), 'en');
    return (first || byId(a, b)) * sign;
  });
}

export function groupTasks(tasks: readonly TaskView[], groupBy: GroupBy = 'state'): TaskGroup[] {
  const sorted = [...tasks].sort(byId);
  if (groupBy === 'state') {
    return BOARD_ORDER.map((k) => ({ key: k, label: STATES[k].label, mark: STATES[k].mark, tasks: sorted.filter((t) => stateKey(t) === k) })).filter((g) => g.tasks.length > 0 || ALWAYS.includes(g.key as StateKey));
  }
  if (groupBy === 'priority') {
    return PRIORITY_ORDER.map((p) => ({ key: p, label: PRIORITIES[p].label, mark: null, tasks: sorted.filter((t) => t.priority === p) })).filter((g) => g.tasks.length > 0);
  }
  const last = (a: string, b: string) => (a === '' ? 1 : b === '' ? -1 : a.localeCompare(b, 'en', { numeric: true }));
  if (groupBy === 'project') {
    const projects = [...new Set(sorted.map((t) => t.project ?? ''))].sort(last);
    return projects.map((p) => ({ key: p || 'none', label: p || 'No project', mark: null, tasks: sorted.filter((t) => (t.project ?? '') === p) }));
  }
  const epics = [...new Set(sorted.map(epicKey))].sort(last);
  return epics.map((e) => ({ key: e || 'none', label: e || 'No epic', mark: null, tasks: sorted.filter((t) => epicKey(t) === e) }));
}
