import assert from 'node:assert/strict';
import { test } from 'node:test';
import { asOf, boardModule, html, NOW, parts, read, sampleJson, task, tasks } from './helpers.mjs';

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
  assert.equal(groups.state.options.length, 10);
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
  assert.match(out, /^<div class="cfc-board" data-group="state" style="--cols:9">/);
  assert.equal(out.match(/<section class="cfc-column"/g).length, 9);
  assert.match(out, /<h3 id="[^"]+"><i class="cfc-mark" data-state="needs-review" aria-hidden="true"><\/i>Needs review<span class="cfc-count">1<\/span><\/h3>/);
  const heads = [...out.matchAll(/aria-labelledby="([^"]+)"/g)].map((m) => m[1]);
  for (const head of heads) assert.ok(out.includes(`<h3 id="${head}">`), head);
  assert.equal(new Set(heads).size, heads.length);
  assert.match(out, /<article class="cfc-task" data-state="in-progress"><b>Pay with a saved card<\/b>/);
  assert.match(out, /Waiting for TSK-104/);
  assert.match(out, /#2/);
});

// Two boards with the same task ids: the sample read once for each of two made-up projects, the second one a day later.
const twoProjects = () => {
  const { readBoard, taskViews } = boardModule;
  const later = sampleJson();
  later.repository.as_of = '2026-12-26T17:54:00Z';
  return [...taskViews(readBoard(sampleJson(), { now: NOW, project: 'Ferry app' })), ...taskViews(readBoard(later, { now: '2026-12-26T18:00:00Z', project: 'Ticket desk' }))];
};

test('a task carries its project and the time of its board, and its key holds both', () => {
  const { taskKey } = boardModule, all = twoProjects();
  assert.equal(task('TSK-102').project, null);
  assert.equal(taskKey(task('TSK-102')), 'TSK-102');
  assert.equal(all.length, tasks.length * 2);
  assert.equal(new Set(all.map(taskKey)).size, all.length);
  const [first, second] = all.filter((t) => t.id === 'TSK-102');
  assert.deepEqual([taskKey(first), first.asOf], ['Ferry app/TSK-102', '2026-12-25T17:54:00Z']);
  assert.deepEqual([taskKey(second), second.asOf], ['Ticket desk/TSK-102', '2026-12-26T17:54:00Z']);
  assert.equal(parts.hasProjects(all), true);
  assert.equal(parts.hasProjects(tasks), false);
});

test('tasks of two projects: a filter and a group by project, and places by project and id', () => {
  const all = twoProjects();
  const groups = filterGroupsOf(all);
  assert.equal(groups[0].key, 'project');
  assert.deepEqual(groups[0].options, [{ value: 'Ferry app', label: 'Ferry app', count: tasks.length }, { value: 'Ticket desk', label: 'Ticket desk', count: tasks.length }]);
  assert.equal(applyFilters(all, { project: ['Ticket desk'] }).every((t) => t.project === 'Ticket desk'), true);
  assert.deepEqual(applyFilters(all, { epic: ['Ferry app/EPC-004'] }).map((t) => t.project).filter((p) => p !== 'Ferry app'), []);
  assert.deepEqual(groupTasks(all, 'project').map((g) => [g.label, g.tasks.length]), [['Ferry app', tasks.length], ['Ticket desk', tasks.length]]);
  const byPlace = sortTasks(all, 'place', 'ascending', { 'Ticket desk/TSK-102': 1, 'Ferry app/TSK-102': 2 });
  assert.deepEqual(byPlace.slice(0, 2).map((t) => t.project), ['Ticket desk', 'Ferry app']);
});

test('TaskBoard and TaskList: two tasks with the same id both stand, each with its project and its own place', () => {
  const all = applyFilters(twoProjects(), { state: ['needs-review'] });
  assert.deepEqual(all.map((t) => t.id), ['TSK-102', 'TSK-102']);
  const twoPlaces = { 'Ferry app/TSK-102': 4, 'Ticket desk/TSK-102': 7 };
  const boardOut = html(TaskBoard, { tasks: all, places: twoPlaces, groupBy: 'project' });
  assert.equal(boardOut.match(/class="cfc-task"/g).length, 2);
  assert.match(boardOut, /<span class="cfc-quiet">Ferry app<\/span><span class="cfc-mono">TSK-102<\/span>/);
  assert.match(boardOut, /#4/);
  assert.match(boardOut, /#7/);
  for (const m of boardOut.matchAll(/aria-labelledby="([^"]+)"/g)) assert.doesNotMatch(m[1], /\s/);
  const listOut = html(TaskList, { tasks: all, places: twoPlaces });
  assert.equal(listOut.match(/<li class="cfc-tr"/g).length, 2);
  assert.match(listOut, /<small>Ferry app, TSK-102<\/small>/);
  assert.match(listOut, /<small>Ticket desk, TSK-102<\/small>/);
  // One project alone: the row names the id only.
  assert.match(html(TaskList, { tasks: [task('TSK-102')] }), /<small>TSK-102<\/small>/);
});

test('QueueRow: an entry with a task of a board shows place, title, project, state, priority and due date', () => {
  const t = task('TSK-103');
  const out = html(parts.QueueRow, { place: 1, title: t.title, entryId: t.id, project: 'Ferry app', state: t.state, priority: t.priority, due: t.due, asOf, people: t.people });
  assert.match(out, /^<div class="cfc-item cfc-entry" data-state="ready-to-merge"><span class="cfc-place" title="Place in the queue: 1">#1<\/span>/);
  assert.match(out, /<span class="cfc-grow"><b>[^<]+<\/b><small>Ferry app, TSK-103<\/small><\/span>/);
  assert.match(out, /<i class="cfc-mark" data-state="ready-to-merge" aria-hidden="true"><\/i>Ready to merge/);
  assert.match(out, /class="cfc-pri"/);
  assert.match(out, /class="cfc-date"/);
});

test('QueueRow: an entry without a task takes its state from the document of Agent Fleet', () => {
  const doc = JSON.parse(read('parts/reference/sample-fleet.json')), states = boardModule.readFleetStates(doc, { age: { current: true, asOf: doc.evaluated_at } });
  const [first, second] = doc.entries;
  const out = html(parts.QueueRow, { place: second.place, title: second.title, project: second.project, state: states.of(second.state), asOf });
  assert.match(out, /<small>No project<\/small>/);
  assert.match(out, /^<div class="cfc-item cfc-entry" data-state="reported">/);
  // What was reported stands under Reported with who wrote it and the time, and the stored value after it. The word stands once.
  assert.match(out, /<b>Reported<\/b> <time dateTime="2026-12-24T15:00:00Z">pier-ops, 24 Dec, 15:00 UTC<\/time><\/span><small class="cfc-quiet">completed<\/small>/i);
  assert.equal(out.match(/Reported/g).length, 1);
  assert.doesNotMatch(out, /cfc-pri|cfc-date|cfc-st/);
  // A value "done" that a run reported: the row shows the run and the time, and no Done.
  const said = structuredClone(doc);
  said.entries[1].state = { ...said.entries[1].state, kind: 'request', value: 'done', name: 'Done', reported: { by: 'quay-dev', run: 'run 12', at: '2026-12-25T11:20:00Z' } };
  const reported = boardModule.readFleetStates(said, { age: { current: true, asOf: said.evaluated_at } }).of(said.entries[1].state);
  const row = html(parts.QueueRow, { place: 2, title: second.title, state: reported, due: null, asOf });
  assert.match(row, /<b>Reported<\/b> <time[^>]*>quay-dev, run 12, 25 Dec, 11:20 UTC<\/time><\/span><small class="cfc-quiet">done<\/small>/);
  assert.doesNotMatch(row, /Done|data-state="done"/);
  // A state that was typed beside the document is not drawn.
  assert.match(html(parts.QueueRow, { place: null, title: first.title, state: { ...first.state }, asOf }), /data-state="unknown"><span class="cfc-place" data-none="">Not in the queue<\/span>/);
  assert.match(html(parts.QueueRow, { place: 1, title: first.title, state: states.of(first.state), asOf, onOpen: () => {} }), /<b><button type="button" class="cfc-open">Order the new ticket printer<\/button><\/b>/);
});

test('Command: the exact text, a button that names what it copies, and a place for the result', () => {
  const command = 'agent-fleet ask answer --id or-ferry-1 --words "<your answer>"';
  const out = html(parts.Command, { command, label: 'Answer the request' });
  assert.match(out, /^<div class="cfc-command"><pre class="cfc-term" tabindex="0" aria-label="Answer the request"><code>agent-fleet ask answer --id or-ferry-1 --words &quot;&lt;your answer&gt;&quot;<\/code><\/pre>/);
  assert.match(out, /<button type="button" class="cfc-btn" data-size="s">Copy command<\/button><span class="cfc-quiet" role="status"><\/span><\/div>$/);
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
