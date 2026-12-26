import assert from 'node:assert/strict';
import { test } from 'node:test';
import { board, boardModule, deliveries, read, sampleJson, task, tasks } from './helpers.mjs';

const { BoardError, STATES, STATE_ORDER, boardSource, countStates, epicState, isReadState, readBoard, taskState, unreadState } = boardModule;

test('readBoard refuses a document of another schema', () => {
  assert.throws(() => readBoard({ ...sampleJson(), schema: 'cf-work/1' }), BoardError);
  assert.throws(() => readBoard(null), BoardError);
  assert.throws(() => readBoard([]), BoardError);
});

test('readBoard refuses a stamp with a missing field', () => {
  const doc = sampleJson();
  delete doc.repository.as_of;
  assert.throws(() => readBoard(doc), /as_of/);
});

test('each value of the export maps to its state key', () => {
  const keys = Object.fromEntries(tasks.map((t) => [t.id, t.state.key]));
  assert.deepEqual(keys, {
    'TSK-101': 'in-progress',
    'TSK-102': 'needs-review',
    'TSK-103': 'ready-to-merge',
    'TSK-104': 'to-do',
    'TSK-105': 'on-hold',
    'TSK-106': 'done',
    'TSK-107': 'done-merge-not-recorded',
    'TSK-108': 'cancelled',
    'TSK-109': 'unknown',
    'TSK-110': 'merged',
  });
});

test('Merged: the work is proved on main and the record is still open', () => {
  const merged = task('TSK-110').state;
  assert.equal(merged.label, 'Merged');
  assert.equal(merged.source.kind, 'verified');
  assert.deepEqual(merged.reasons.at(-1), { key: 'record_open', detail: 'the record says todo' });
  assert.equal(boardModule.isReadState(merged), true);
  assert.equal(boardModule.isOnMain(merged.key), true);
  const doc = sampleJson();
  doc.tasks.find((t) => t.id === 'TSK-110').record_status = { value: null, source: null, visibility: null, missing: { key: 'record_unreadable', detail: 'the record cannot be read' } };
  assert.equal(boardModule.taskViews(readBoard(doc)).find((t) => t.id === 'TSK-110').state.key, 'done');
  // A record that says complete without a merge stays Not proven, never Merged.
  assert.equal(task('TSK-107').state.label, 'Not proven');
});

test('the sample holds every state key, and the map holds words for each', () => {
  const seen = new Set(tasks.map((t) => t.state.key));
  // A board never gives these six. They come from a document of Agent Fleet: see fleet.test.mjs.
  const fleetOnly = ['received', 'reported', 'saved', 'applied', 'expired', 'deprecated'];
  for (const key of STATE_ORDER) {
    if (fleetOnly.includes(key)) assert.ok(!seen.has(key), `a board gave the state ${key}`);
    else assert.ok(seen.has(key), `the sample has no task with the state ${key}`);
    assert.ok(STATES[key].label.length > 0 && STATES[key].help.length > 0, key);
  }
  assert.equal(STATE_ORDER.length, Object.keys(STATES).length);
});

test('a state is verified or unknown, never reported', () => {
  for (const t of tasks) assert.notEqual(t.state.source.kind, 'reported', t.id);
  assert.equal(task('TSK-106').state.source.kind, 'verified');
  assert.equal(task('TSK-109').state.source.kind, 'unknown');
  assert.match(task('TSK-109').state.source.missing, /two branches/);
});

test('a value that this version does not know is Unknown, with the value in the reason', () => {
  const doc = sampleJson();
  doc.tasks[0].state.value = 'paused';
  const state = taskState(readBoard(doc).tasks[0], readBoard(doc));
  assert.equal(state.key, 'unknown');
  assert.match(state.reasons[0].detail, /paused/);
});

test('only this module makes a state that the parts accept', () => {
  assert.ok(isReadState(task('TSK-101').state));
  assert.ok(isReadState(epicState(board.epics[0], board)));
  assert.equal(isReadState({ ...task('TSK-101').state }), false);
  assert.equal(isReadState({ key: 'done', label: 'Done', help: '', reasons: [], source: boardSource(board) }), false);
  assert.equal(unreadState().key, 'unknown');
});

test('priority: a record without one is "none", a missing source is "unknown"', () => {
  assert.equal(task('TSK-103').priority, 'critical');
  assert.equal(task('TSK-104').priority, 'none');
  const doc = sampleJson();
  doc.tasks[0].priority = { value: null, source: null, visibility: null, missing: { key: 'not_supported_by_version', detail: 'not supported by this version' } };
  assert.equal(boardModule.taskViews(readBoard(doc))[0].priority, 'unknown');
});

test('people are null when the repository shows no names', () => {
  assert.deepEqual(task('TSK-102').people, ['pier-ops', 'quay-dev']);
  assert.deepEqual(task('TSK-103').people, []);
  const doc = sampleJson();
  doc.repository.people = { value: null, source: null, visibility: null, missing: { key: 'not_supported_by_version', detail: 'not supported by this version' } };
  for (const t of boardModule.taskViews(readBoard(doc))) assert.equal(t.people, null, t.id);
});

test('a task waits for the tasks it depends on that are not done', () => {
  assert.deepEqual(task('TSK-105').waitingFor, ['TSK-104']);
  assert.deepEqual(task('TSK-101').waitingFor, []);
});

test('a task takes the target date of its epic, without a history', () => {
  assert.equal(task('TSK-101').due.date, '2027-01-05');
  assert.deepEqual(task('TSK-101').due.moves, []);
  assert.equal(task('TSK-110').due, null);
});

test('deliveries keep the order of the record, with first date, moves and what is missing', () => {
  assert.deepEqual(deliveries.map((d) => d.id), ['D-1', 'D-2', 'D-3']);
  const [first, second, third] = deliveries;
  assert.equal(first.next, true);
  assert.equal(second.next, false);
  assert.equal(first.due.date, '2027-01-05');
  assert.equal(first.due.firstDate, '2026-12-18');
  assert.equal(first.due.moves.length, 2);
  assert.deepEqual(second.stillMissing, ['TSK-104 is To do', 'TSK-105 is On hold', 'TSK-109 is Unknown']);
  assert.equal(third.state.key, 'done');
  assert.equal(third.due, null);
});

test('a board older than 24 hours: every state is Unknown, with the last known state and its time', () => {
  const { boardAge, taskViews, deliveryViews, conditionViews, BOARD_OLD_HOURS } = boardModule;
  assert.equal(BOARD_OLD_HOURS, 24);
  // The sample is as of 2026-12-25T17:54:00Z.
  const fresh = readBoard(sampleJson(), { now: '2026-12-26T17:54:00Z' });
  assert.deepEqual(boardAge(fresh), { hours: 24, old: false, asOf: '2026-12-25T17:54:00Z' });
  assert.equal(taskViews(fresh).find((t) => t.id === 'TSK-106').state.key, 'done');
  assert.equal(taskViews(fresh).find((t) => t.id === 'TSK-106').state.lastKnown, null);

  const old = readBoard(sampleJson(), { now: '2026-12-26T17:55:00Z' });
  assert.equal(boardAge(old).old, true);
  const views = taskViews(old), was = Object.fromEntries(tasks.map((t) => [t.id, t.state]));
  for (const t of views) {
    assert.equal(t.state.key, 'unknown', t.id);
    assert.equal(t.state.source.kind, 'unknown', t.id);
    assert.equal(t.state.source.at, '2026-12-25T17:54:00Z', t.id);
    assert.deepEqual(t.state.reasons, [{ key: 'board_old', detail: 'the board is older than 24 hours' }]);
    assert.deepEqual(t.state.lastKnown, { key: was[t.id].key, label: was[t.id].label, at: '2026-12-25T17:54:00Z' }, t.id);
    assert.equal(isReadState(t.state), true);
  }
  // The other values stay.
  const before = task('TSK-103'), after = views.find((t) => t.id === 'TSK-103');
  assert.equal(after.priority, before.priority);
  assert.deepEqual(after.due, before.due);
  assert.deepEqual(after.waitingFor, before.waitingFor);
  assert.equal(countStates(views).unknown, views.length);
  for (const d of deliveryViews(old)) assert.equal(d.state.key, 'unknown');
  for (const c of conditionViews(old)) assert.equal(c.state.key, 'unknown');
  assert.equal(epicState(old.epics[0], old).lastKnown.label, epicState(board.epics[0], board).label);
});

test('with a verdict of the caller the reader calculates no age of its own', () => {
  const { boardAge, taskViews } = boardModule;
  // The caller counts from its last fetch of main. By the export time alone this board would be two days old.
  const current = readBoard(sampleJson(), { now: '2026-12-27T17:54:00Z', age: { current: true, asOf: '2026-12-27T17:00:00Z' } });
  assert.deepEqual(boardAge(current), { hours: null, old: false, asOf: '2026-12-27T17:00:00Z' });
  assert.equal(taskViews(current).find((t) => t.id === 'TSK-106').state.key, 'done');
  // And the other way: fresh by the export time, not current for the caller.
  const stale = readBoard(sampleJson(), { now: '2026-12-25T18:00:00Z', age: { current: false, asOf: '2026-12-20T08:00:00Z' } });
  assert.deepEqual(boardAge(stale), { hours: null, old: true, asOf: '2026-12-20T08:00:00Z' });
  const state = taskViews(stale).find((t) => t.id === 'TSK-106').state;
  assert.equal(state.key, 'unknown');
  assert.deepEqual(state.reasons, [{ key: 'board_old', detail: 'the board is not current' }]);
  assert.deepEqual(state.lastKnown, { key: 'done', label: 'Done', at: '2026-12-20T08:00:00Z' });
  assert.equal(state.source.at, '2026-12-20T08:00:00Z');
  for (const bad of [{ current: 'no', asOf: '2026-12-20T08:00:00Z' }, { current: false }, { current: false, asOf: 'last week' }, 'old']) {
    assert.throws(() => readBoard(sampleJson(), { age: bad }), BoardError);
  }
});

test('without a time of the read no age is checked, and a time that is no ISO time is refused', () => {
  assert.deepEqual(boardModule.boardAge(board), { hours: null, old: false, asOf: '2026-12-25T17:54:00Z' });
  assert.throws(() => readBoard(sampleJson(), { now: 'yesterday' }), BoardError);
  const doc = sampleJson();
  doc.repository.as_of = 'no time';
  assert.equal(boardModule.boardAge(readBoard(doc, { now: '2026-12-26T00:00:00Z' })).old, true);
});

test('a board without a goal has no deliveries', () => {
  const doc = sampleJson();
  doc.goal = { value: null, source: null, visibility: 'repository', missing: { key: 'no_goal_record', detail: 'no goal record on main' } };
  assert.deepEqual(boardModule.deliveryViews(readBoard(doc)), []);
});

test('countStates gives one number for each key and counts a typed state as unknown', () => {
  const counts = countStates(tasks);
  assert.equal(counts.done, 1);
  assert.equal(counts.merged, 1);
  assert.equal(counts['done-merge-not-recorded'], 1);
  assert.equal(counts.cancelled, 1);
  assert.equal(Object.values(counts).reduce((a, b) => a + b, 0), tasks.length);
  const typed = { ...tasks[0], state: { ...tasks[0].state, key: 'done' } };
  assert.equal(countStates([typed]).unknown, 1);
  assert.equal(countStates([typed]).done, 0);
});

test('the source of the board names Git and the time of the export', () => {
  assert.deepEqual(boardSource(board), { kind: 'verified', source: 'Git and host', run: null, at: '2026-12-25T17:54:00Z', missing: null, thisMachineOnly: false });
});

test('states.json maps every state of the export and uses only marks that the sheet draws', () => {
  const file = JSON.parse(read('look/states.json'));
  assert.deepEqual(Object.keys(file.board).sort(), ['done', 'in_progress', 'needs_review', 'on_hold', 'ready_to_merge', 'to_do', 'unknown']);
  const sheet = read('look/parts.css');
  for (const [key, words] of Object.entries(file.states)) assert.ok(sheet.includes(`cfc-mark[data-state="${words.mark}"]`), `${key}: the sheet has no mark ${words.mark}`);
});
