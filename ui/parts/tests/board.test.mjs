import assert from 'node:assert/strict';
import { test } from 'node:test';
import { board, boardModule, deliveries, NOW, read, readNow, sampleJson, task, tasks } from './helpers.mjs';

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
  assert.equal(boardModule.taskViews(readNow(doc)).find((t) => t.id === 'TSK-110').state.key, 'done');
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
  const read = readNow(doc), state = taskState(read.tasks[0], read);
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
  assert.equal(boardModule.taskViews(readNow(doc))[0].priority, 'unknown');
});

test('people are null when the repository shows no names', () => {
  assert.deepEqual(task('TSK-102').people, ['pier-ops', 'quay-dev']);
  assert.deepEqual(task('TSK-103').people, []);
  const doc = sampleJson();
  doc.repository.people = { value: null, source: null, visibility: null, missing: { key: 'not_supported_by_version', detail: 'not supported by this version' } };
  for (const t of boardModule.taskViews(readNow(doc))) assert.equal(t.people, null, t.id);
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
  assert.deepEqual(boardAge(fresh), { hours: 24, old: false, asOf: '2026-12-25T17:54:00Z', judged: true });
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
  assert.deepEqual(boardAge(current), { hours: null, old: false, asOf: '2026-12-27T17:00:00Z', judged: true });
  assert.equal(taskViews(current).find((t) => t.id === 'TSK-106').state.key, 'done');
  // And the other way: fresh by the export time, not current for the caller.
  const stale = readBoard(sampleJson(), { now: '2026-12-25T18:00:00Z', age: { current: false, asOf: '2026-12-20T08:00:00Z' } });
  assert.deepEqual(boardAge(stale), { hours: null, old: true, asOf: '2026-12-20T08:00:00Z', judged: true });
  const state = taskViews(stale).find((t) => t.id === 'TSK-106').state;
  assert.equal(state.key, 'unknown');
  assert.deepEqual(state.reasons, [{ key: 'board_old', detail: 'the board is not current' }]);
  assert.deepEqual(state.lastKnown, { key: 'done', label: 'Done', at: '2026-12-20T08:00:00Z' });
  assert.equal(state.source.at, '2026-12-20T08:00:00Z');
  for (const bad of [{ current: 'no', asOf: '2026-12-20T08:00:00Z' }, { current: false }, { current: false, asOf: 'last week' }, 'old']) {
    assert.throws(() => readBoard(sampleJson(), { age: bad }), BoardError);
  }
});

test('a time of the read that is no ISO time is refused, and a board time that cannot be read counts as old', () => {
  assert.deepEqual(boardModule.boardAge(board), { hours: 0.1, old: false, asOf: '2026-12-25T17:54:00Z', judged: true });
  assert.equal(NOW, '2026-12-25T18:00:00Z');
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

// ---------- a state is shown only when the data proves it

const NO_MERGE = { missing: { detail: 'no merge on main names the task', key: 'no_merge' }, source: 'git', value: null, visibility: 'repository' };
const stateOf = (doc, id) => boardModule.taskViews(readNow(doc)).find((t) => t.id === id).state;

test('Done and Merged need the merge on main in the same document; the state word alone gives Not proven with what is missing', () => {
  // TSK-106 says done and has the merge: Done. TSK-110 says done, has the merge, and its record is open: Merged.
  assert.equal(task('TSK-106').state.key, 'done');
  assert.equal(task('TSK-110').state.key, 'merged');
  // The word stays "done", the fact of the merge is gone.
  const noFact = sampleJson();
  noFact.tasks.find((t) => t.id === 'TSK-106').facts.merge_on_main = NO_MERGE;
  const first = stateOf(noFact, 'TSK-106');
  assert.equal(first.label, 'Not proven');
  assert.deepEqual(first.reasons[0], { key: 'merge_not_in_data', detail: 'the state says done: no merge on main names the task' });
  assert.equal(boardModule.isOnMain(first.key), false);
  assert.equal(boardModule.taskViews(readNow(noFact)).find((t) => t.id === 'TSK-106').mergedAt, null);
  // The fact is there, and on_main does not say proven.
  const notProven = sampleJson();
  notProven.tasks.find((t) => t.id === 'TSK-110').on_main = { reasons: [{ detail: 'the merge commit is not on main', key: 'not_on_main' }], value: 'not_found' };
  const second = stateOf(notProven, 'TSK-110');
  assert.equal(second.label, 'Not proven');
  assert.match(second.reasons[0].detail, /the merge commit is not on main/);
  // A merge that names no commit, or no source, proves nothing.
  const noCommit = sampleJson();
  noCommit.tasks.find((t) => t.id === 'TSK-106').facts.merge_on_main.value.commit = '';
  assert.equal(stateOf(noCommit, 'TSK-106').label, 'Not proven');
  const noSource = sampleJson();
  noSource.tasks.find((t) => t.id === 'TSK-106').facts.merge_on_main.source = null;
  assert.match(stateOf(noSource, 'TSK-106').reasons[0].detail, /names no source/);
  // Not proven is not counted as done.
  const counts = countStates(boardModule.taskViews(readNow(noFact)));
  assert.equal(counts.done, 0);
  assert.equal(counts['done-merge-not-recorded'], 2);
});

test('a delivery, a condition and an epic are Done only when the tasks they name are on main in the same document', () => {
  const { deliveryViews, conditionViews } = boardModule;
  assert.equal(deliveries[2].state.key, 'done');
  // D-3 names TSK-110. Without the merge of TSK-110 the word "done" of the delivery is not proven.
  const doc = sampleJson();
  doc.tasks.find((t) => t.id === 'TSK-110').facts.merge_on_main = NO_MERGE;
  const third = deliveryViews(readNow(doc))[2];
  assert.equal(third.state.label, 'Not proven');
  assert.deepEqual(third.stillMissing, ['TSK-110 is Not proven']);
  // A delivery that names nothing, and one that names a task the board does not hold.
  const empty = sampleJson();
  empty.goal.value.deliveries[2].scope = [];
  assert.match(deliveryViews(readNow(empty))[2].state.reasons[0].detail, /names nothing that proves it/);
  const gone = sampleJson();
  gone.goal.value.deliveries[2].scope = ['TSK-999'];
  assert.deepEqual(deliveryViews(readNow(gone))[2].stillMissing, ['TSK-999 is not on the board']);
  // A condition and an epic that say done while TSK-101 is In progress.
  const early = sampleJson();
  early.goal.value.finished_when[0].state = { reasons: [], value: 'done' };
  early.goal.value.finished_when[0].proven_by[0].state = { reasons: [], value: 'done' };
  early.epics[0].state = { reasons: [], value: 'done' };
  const read = readNow(early), condition = conditionViews(read)[0];
  assert.equal(condition.state.label, 'Not proven');
  assert.equal(condition.provenBy[0].state.label, 'Not proven');
  assert.ok(condition.stillMissing.includes('TSK-101 is In progress'));
  assert.equal(epicState(read.epics[0], read).label, 'Not proven');
});

test('a board without a time of its read and without a verdict backs no state: Unknown, with the reason and the last known state', () => {
  const { boardAge, taskViews, deliveryViews } = boardModule;
  const bare = readBoard(sampleJson());
  assert.deepEqual(boardAge(bare), { hours: null, old: true, asOf: '2026-12-25T17:54:00Z', judged: false });
  for (const t of taskViews(bare)) {
    assert.equal(t.state.key, 'unknown', t.id);
    assert.deepEqual(t.state.reasons, [{ key: 'age_not_known', detail: 'the age of the board is not known' }], t.id);
    assert.equal(t.state.lastKnown.label, task(t.id).state.label, t.id);
  }
  for (const d of deliveryViews(bare)) assert.equal(d.state.key, 'unknown');
  // The source of the whole board says the same, so that a row of a project shows no Verified mark.
  const from = boardSource(bare);
  assert.equal(from.kind, 'unknown');
  assert.equal(from.missing, 'the age of the board is not known');
  assert.equal(boardSource(readBoard(sampleJson(), { now: '2026-12-27T17:54:00Z' })).kind, 'unknown');
  assert.equal(countStates(taskViews(bare)).done, 0);
});

test('a board that is stamped after the time of the read is Unknown; two minutes between clocks are allowed', () => {
  const { boardAge, taskViews, CLOCK_DIFFERENCE_MINUTES } = boardModule;
  assert.equal(CLOCK_DIFFERENCE_MINUTES, 2);
  // The sample is as of 17:54:00. Read at 17:52:00, the board is two minutes ahead: that is allowed.
  const near = readBoard(sampleJson(), { now: '2026-12-25T17:52:00Z' });
  assert.equal(boardAge(near).old, false);
  assert.equal(taskViews(near).find((t) => t.id === 'TSK-106').state.key, 'done');
  assert.equal(boardSource(near).kind, 'verified');
  // Read at 17:51:59, it is ahead by one second more.
  for (const now of ['2026-12-25T17:51:59Z', '2026-12-25T09:00:00Z', '2026-12-01T00:00:00Z']) {
    const ahead = readBoard(sampleJson(), { now });
    assert.equal(boardAge(ahead).old, true, now);
    assert.equal(boardAge(ahead).judged, true, now);
    for (const t of taskViews(ahead)) {
      assert.equal(t.state.key, 'unknown', t.id);
      assert.deepEqual(t.state.reasons, [{ key: 'board_in_future', detail: 'the time of the board lies in the future' }], t.id);
      assert.equal(t.state.source.kind, 'unknown', t.id);
    }
    assert.equal(taskViews(ahead).find((t) => t.id === 'TSK-106').state.lastKnown.label, 'Done');
    assert.equal(boardSource(ahead).kind, 'unknown');
    assert.equal(boardSource(ahead).missing, 'the time of the board lies in the future');
    assert.equal(countStates(taskViews(ahead)).done, 0);
  }
});

test('a board for which Git was not read backs no state', () => {
  const notRead = sampleJson();
  notRead.sources.find((s) => s.id === 'git').read = false;
  notRead.sources.find((s) => s.id === 'git').missing = { key: 'no_repository', detail: 'the folder is no repository' };
  const state = stateOf(notRead, 'TSK-106');
  assert.equal(state.key, 'unknown');
  assert.deepEqual(state.reasons, [{ key: 'source_not_read', detail: 'Git was not read: the folder is no repository' }]);
  assert.equal(state.source.kind, 'unknown');
  const none = sampleJson();
  none.sources = [];
  assert.equal(stateOf(none, 'TSK-106').reasons[0].detail, 'Git was not read');
  assert.equal(boardSource(readNow(none)).kind, 'unknown');
});

test('a date of an epic that names no source is not shown as a date', () => {
  const doc = sampleJson();
  doc.epics[0].target_date.source = null;
  const due = boardModule.taskViews(readNow(doc)).find((t) => t.id === 'TSK-101').due;
  assert.equal(due.date, null);
  assert.equal(due.source.kind, 'unknown');
});

test('a row with a fault is left out and named, and the rest of the board is read', () => {
  const { boardLeftOut, taskViews, deliveryViews, conditionViews } = boardModule;
  assert.deepEqual(boardLeftOut(board), []);
  const doc = sampleJson();
  delete doc.tasks.find((t) => t.id === 'TSK-101').record_status;
  doc.tasks.find((t) => t.id === 'TSK-102').state = { value: 'needs_review' };
  doc.tasks.find((t) => t.id === 'TSK-103').facts = null;
  doc.tasks.push(null, { title: 'A row without an id' });
  doc.epics[1].target_date = '2026-12-20';
  doc.goal.value.deliveries[0].state = 'in_progress';
  doc.goal.value.finished_when[0].proven_by = [{ proof: 'EPC-004' }];
  const read = readNow(doc), views = taskViews(read);
  assert.deepEqual(views.map((t) => t.id), ['TSK-104', 'TSK-105', 'TSK-106', 'TSK-107', 'TSK-108', 'TSK-109', 'TSK-110']);
  assert.equal(views.find((t) => t.id === 'TSK-106').state.key, 'done');
  assert.deepEqual(deliveryViews(read).map((d) => d.id), ['D-2', 'D-3']);
  assert.deepEqual(conditionViews(read), []);
  assert.deepEqual(boardLeftOut(read), [
    { kind: 'epic', id: 'EPC-005', detail: 'target_date is missing or has another form' },
    { kind: 'task', id: 'TSK-101', detail: 'record_status is missing or has another form' },
    { kind: 'task', id: 'TSK-102', detail: 'state is missing or has another form' },
    { kind: 'task', id: 'TSK-103', detail: 'facts.merge_on_main is missing or has another form' },
    { kind: 'task', id: null, detail: 'row 11: the row is no object' },
    { kind: 'task', id: null, detail: 'row 12: the id is missing' },
    { kind: 'condition', id: 'FW-1', detail: 'proven_by is no list of proofs' },
    { kind: 'delivery', id: 'D-1', detail: 'state is missing or has another form' },
  ]);
  // The value that was handed in is not changed.
  assert.equal(doc.tasks.length, 12);
  // A task of the epic that was left out has no date of that epic, and it does not break the page.
  assert.equal(views.find((t) => t.id === 'TSK-104').due, null);
});

test('an id that stands twice is refused: neither row is shown, and the line names the id', () => {
  const { boardLeftOut, taskViews } = boardModule;
  const doc = sampleJson();
  // The second TSK-106 says to_do. Before, both rows took the state of the last one.
  const twin = structuredClone(doc.tasks.find((t) => t.id === 'TSK-106'));
  twin.state = { reasons: [], value: 'to_do' };
  doc.tasks.push(twin);
  const read = readNow(doc), views = taskViews(read);
  assert.equal(views.length, 9);
  assert.equal(views.some((t) => t.id === 'TSK-106'), false);
  assert.deepEqual(boardLeftOut(read), [{ kind: 'task', id: 'TSK-106', detail: 'the id stands 2 times on the board, so none of these rows is shown' }]);
  // The epic that names TSK-106 still stands, and a task that waits for it keeps waiting.
  assert.equal(read.epics.length, 2);
});

test('a goal of another form is left out and named, and the tasks stay', () => {
  const { boardLeftOut, taskViews, deliveryViews, conditionViews } = boardModule;
  const doc = sampleJson();
  doc.goal.value.deliveries = 'D-1';
  const read = readNow(doc);
  assert.deepEqual(deliveryViews(read), []);
  assert.deepEqual(conditionViews(read), []);
  assert.equal(taskViews(read).length, 10);
  assert.deepEqual(boardLeftOut(read).map((x) => x.kind), ['goal']);
});

test('the records that the export could not read stand in the same list', () => {
  const doc = sampleJson();
  doc.damaged_records = [{ path: 'project-management/tasks/TSK-111.md', error: 'the front matter has no status' }];
  assert.deepEqual(boardModule.boardLeftOut(readNow(doc)), [{ kind: 'record', id: 'project-management/tasks/TSK-111.md', detail: 'the front matter has no status' }]);
});

test('states.json maps every state of the export and uses only marks that the sheet draws', () => {
  const file = JSON.parse(read('look/states.json'));
  assert.deepEqual(Object.keys(file.board).sort(), ['done', 'in_progress', 'needs_review', 'on_hold', 'ready_to_merge', 'to_do', 'unknown']);
  const sheet = read('look/parts.css');
  for (const [key, words] of Object.entries(file.states)) assert.ok(sheet.includes(`cfc-mark[data-state="${words.mark}"]`), `${key}: the sheet has no mark ${words.mark}`);
});
