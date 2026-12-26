import assert from 'node:assert/strict';
import { test } from 'node:test';
import { asOf, html, parts, tasks } from './helpers.mjs';

const { TaskBoard, TaskList, FilterBar, SidePanel, applyFilters, filterGroupsOf, groupTasks, shownTotal, sortTasks } = parts;
const ids = (list) => list.map((t) => t.id);
const places = { 'TSK-103': 1, 'TSK-101': 2 };

test('applyFilters: cancelled tasks show only when the state filter names them', () => {
  assert.equal(shownTotal(tasks), 9);
  assert.ok(!ids(applyFilters(tasks, {})).includes('TSK-108'));
  assert.deepEqual(ids(applyFilters(tasks, { state: ['cancelled'] })), ['TSK-108']);
});

test('applyFilters: values add up inside a group and narrow between groups', () => {
  assert.deepEqual(ids(applyFilters(tasks, { state: ['done', 'merged', 'to-do'] })), ['TSK-104', 'TSK-106', 'TSK-110']);
  assert.deepEqual(ids(applyFilters(tasks, { state: ['done', 'to-do'], epic: ['EPC-004'] })), ['TSK-106']);
  assert.deepEqual(ids(applyFilters(tasks, { priority: ['none'] })), ['TSK-104', 'TSK-107']);
  assert.deepEqual(ids(applyFilters(tasks, { people: ['pier-ops'] })), ['TSK-102', 'TSK-105', 'TSK-109']);
  assert.deepEqual(ids(applyFilters(tasks, { people: [''] })), ['TSK-103', 'TSK-104', 'TSK-107']);
  assert.deepEqual(ids(applyFilters(tasks, { state: [] })), ids(applyFilters(tasks, {})));
});

test('filterGroupsOf: a priority without a task stays, other empty values are left out', () => {
  const groups = Object.fromEntries(filterGroupsOf(tasks).map((g) => [g.key, g]));
  assert.deepEqual(Object.keys(groups), ['state', 'priority', 'epic', 'people']);
  assert.deepEqual(groups.priority.options.map((o) => [o.value, o.count]), [['critical', 1], ['high', 1], ['normal', 3], ['low', 2], ['none', 3]]);
  assert.equal(groups.state.options.length, 9);
  assert.deepEqual(groups.epic.options.map((o) => o.label), ['No epic', 'EPC-004', 'EPC-005']);
  assert.deepEqual(groups.people.options.map((o) => o.label), ['Unassigned', 'pier-ops', 'quay-dev']);
  const onlyDone = filterGroupsOf(tasks.filter((t) => t.state.key === 'done'));
  assert.deepEqual(onlyDone.find((g) => g.key === 'state').options.map((o) => o.value), ['done']);
  assert.equal(onlyDone.find((g) => g.key === 'priority').options.find((o) => o.value === 'critical').count, 0);
});

test('filterGroupsOf: no assignee group when the repository shows no names', () => {
  const nameless = tasks.map((t) => ({ ...t, people: null }));
  assert.ok(!filterGroupsOf(nameless).some((g) => g.key === 'people'));
});

test('sortTasks: by priority the highest comes first, and the id breaks a tie', () => {
  const byPriority = ids(sortTasks(tasks, 'priority'));
  assert.equal(byPriority[0], 'TSK-103');
  assert.equal(byPriority[1], 'TSK-101');
  assert.deepEqual(byPriority.slice(2, 5), ['TSK-102', 'TSK-106', 'TSK-109']);
  assert.deepEqual(ids(sortTasks(tasks, 'id', 'descending')).slice(0, 2), ['TSK-110', 'TSK-109']);
  assert.deepEqual(ids(sortTasks(tasks, 'place', 'ascending', places)).slice(0, 2), ['TSK-103', 'TSK-101']);
  assert.equal(ids(sortTasks(tasks, 'due'))[0], 'TSK-104');
  assert.equal(ids(sortTasks(tasks, 'due')).at(-1), 'TSK-110');
});

test('groupTasks: by state the five work columns always stand, the others only with a task', () => {
  const open = applyFilters(tasks, {});
  assert.deepEqual(groupTasks(open, 'state').map((g) => g.key), ['to-do', 'on-hold', 'in-progress', 'needs-review', 'ready-to-merge', 'merged', 'done', 'done-merge-not-recorded', 'unknown']);
  assert.deepEqual(groupTasks([tasks[0]], 'state').map((g) => [g.key, g.tasks.length]), [['to-do', 0], ['in-progress', 1], ['needs-review', 0], ['ready-to-merge', 0], ['done', 0]]);
  assert.deepEqual(groupTasks(open, 'priority').map((g) => g.label), ['Critical', 'High', 'Normal', 'Low', 'No priority']);
  assert.deepEqual(groupTasks(open, 'epic').map((g) => g.label), ['EPC-004', 'EPC-005', 'No epic']);
});

test('TaskBoard: one named column for each state, with its count and its cards', () => {
  const out = html(TaskBoard, { tasks: applyFilters(tasks, {}), asOf, places });
  assert.match(out, /^<div class="cfc-board" data-group="state" style="--cols:8">/);
  assert.equal(out.match(/<section class="cfc-column"/g).length, 9);
  assert.match(out, /<h3 id="[^"]+"><i class="cfc-mark" data-state="needs-review" aria-hidden="true"><\/i>Needs review<span class="cfc-count">1<\/span><\/h3>/);
  const heads = [...out.matchAll(/aria-labelledby="([^"]+)"/g)].map((m) => m[1]);
  for (const head of heads) assert.ok(out.includes(`<h3 id="${head}">`), head);
  assert.equal(new Set(heads).size, heads.length);
  assert.match(out, /<article class="cfc-task" data-state="in-progress"><b>Pay with a saved card<\/b>/);
  assert.match(out, /Waiting for TSK-104/);
  assert.match(out, /#2/);
});

test('TaskBoard: with onOpen a card is a button, so the keyboard reaches it', () => {
  const out = html(TaskBoard, { tasks: [tasks[0]], asOf, onOpen: () => {} });
  assert.match(out, /<button type="button" class="cfc-task" data-state="in-progress">/);
  assert.doesNotMatch(out, /<article/);
});

test('TaskBoard: an empty column says so, and a board without a task is the empty state', () => {
  assert.match(html(TaskBoard, { tasks: [tasks[0]], asOf }), /<p class="cfc-quiet cfc-column-e">No tasks<\/p>/);
  assert.match(html(TaskBoard, { tasks: [], asOf, emptyText: 'No task matches the filters.' }), /^<div class="cfc-empty"><b>No tasks<\/b><p>No task matches the filters\.<\/p><\/div>$/);
});

test('TaskBoard: a task with a typed state stands in the Unknown column', () => {
  const typed = { ...tasks[0], state: { ...tasks[0].state, key: 'done' } };
  const out = html(TaskBoard, { tasks: [typed], asOf });
  assert.match(out, /class="cfc-task" data-state="unknown"/);
});

test('TaskList: six columns, one row for each task, sorted as asked', () => {
  const out = html(TaskList, { tasks: applyFilters(tasks, {}), asOf, places, sortBy: 'priority' });
  assert.match(out, /^<div class="cfc-rows" role="group" aria-label="Tasks"><div class="cfc-hd"><span>Task<\/span><span>State<\/span><span>Priority<\/span><span>Queue<\/span><span>Due date<\/span><span>Assignee<\/span><\/div>/);
  const rows = [...out.matchAll(/<li class="cfc-tr" data-state="([^"]+)" data-pri="(-?\d)">/g)];
  assert.equal(rows.length, 9);
  assert.deepEqual(rows[0].slice(1), ['ready-to-merge', '4']);
  assert.match(out, /<span class="cfc-t">Refund within one day<\/span><small>TSK-103<\/small>/);
  assert.match(out, /Unassigned/);
  assert.match(out, /<span class="cfc-who" title="quay-dev"><span aria-hidden="true">QD<\/span><span class="cfc-vh">quay-dev<\/span><\/span>/);
});

test('TaskList: with onSort a column head is a button that names its order', () => {
  const out = html(TaskList, { tasks, asOf, sortBy: 'priority', sortDirection: 'ascending', onSort: () => {} });
  assert.match(out, /<button type="button" data-sort="ascending" aria-label="Priority, sorted ascending\. Sort descending">Priority<\/button>/);
  assert.match(out, /<button type="button" aria-label="Sort by State">State<\/button>/);
  assert.match(out, /<span>Assignee<\/span>/);
});

test('TaskList: with onOpen the title is a button, and without a task it is the empty state', () => {
  assert.match(html(TaskList, { tasks: [tasks[0]], asOf, onOpen: () => {} }), /<button type="button" class="cfc-open cfc-t">Pay with a saved card<\/button>/);
  assert.match(html(TaskList, { tasks: [], asOf }), /^<div class="cfc-empty">/);
});

test('FilterBar: one button for each group, the count of all rows, and no clear button without a choice', () => {
  const out = html(FilterBar, { groups: filterGroupsOf(tasks), chosen: {}, onChange: () => {}, shown: 9, total: 9 });
  assert.match(out, /^<div class="cfc-row cfc-filters" role="group" aria-label="Filters">/);
  assert.equal(out.match(/<button[^>]*data-filter="/g).length, 4);
  assert.match(out, /<button[^>]*class="cfc-btn"/);
  assert.match(out, /aria-haspopup="menu"/);
  assert.match(out, /<span class="cfc-quiet cfc-num" role="status">9 tasks<\/span>/);
  assert.doesNotMatch(out, /Clear filters/);
});

test('FilterBar: with a choice it shows how many are chosen, the rows left, and the clear button', () => {
  const out = html(FilterBar, { groups: filterGroupsOf(tasks), chosen: { state: ['done', 'to-do'] }, onChange: () => {}, shown: 3, total: 9, noun: 'tasks' });
  assert.match(out, /<span>State<\/span><span class="cfc-count">2<span class="cfc-vh"> chosen<\/span><\/span>/);
  assert.match(out, /3 of 9 tasks/);
  assert.match(out, /<button type="button" class="cfc-btn" data-variant="quiet" data-size="s">Clear filters<\/button>/);
});

test('SidePanel: closed, it leaves nothing in the page', () => {
  assert.equal(html(SidePanel, { open: false, onClose: () => {}, title: 'Task' }, 'content'), '');
});
