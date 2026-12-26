// The conditions of a goal, and the states of a document of Agent Fleet. All names are made up.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { board, boardModule, CURRENT, html, parts, read, sampleJson } from './helpers.mjs';

const { BoardError, FLEET_SCHEMA, STATES, conditionViews, isReadState, readBoard, readFleetStates } = boardModule;
const { StateSign, SourceMark } = parts;

const ref = (id, extra = {}) => ({ id, path: `${id}.json`, as_of: '2027-01-07T09:10:00Z', digest: null, problem: null, last_good: null, ...extra });
const state = (kind, value, name, basis, extra = {}) => ({ kind, value, name, basis, reasons: [], reported: null, source: ref(kind === 'task' ? 'board:ferry-app' : 'queue'), ...extra });

const fleetDoc = () => ({
  schema: 'agent-fleet-hub/v1',
  view: 'queue',
  fleet_id: 'fleet-ferry',
  evaluated_at: '2027-01-07T09:10:00Z',
  entries: [
    { id: 'q-1', state: state('entry', 'dispatched', 'In progress', 'verified') },
    { id: 'q-2', state: state('entry', 'completed', 'Reported', 'reported', { reported: { by: 'tm-quay', run: null, at: '2027-01-06T15:00:00Z' } }) },
    { id: 'q-3', state: state('task', 'not_proven', 'Not proven', 'verified') },
    { id: 'q-4', state: state('task', null, 'Unknown', 'unknown', { reasons: [{ key: 'BOARD_OLD', detail: 'the board is older than 24 hours' }], source: ref('board:ferry-app', { as_of: '2027-01-05T11:00:00Z', problem: { code: 'BOARD_OLD', detail: 'the board is older than 24 hours' }, last_good: '2027-01-05T11:00:00Z' }) }) },
  ],
  requests: [
    { id: 'or-1', state: state('request', 'received', 'Received', 'verified'), answer: { state: state('answer', 'reported', 'Delivered', 'reported', { reported: { by: 'tm-pier', run: 'run 4', at: '2027-01-07T08:00:00Z' } }) } },
    { id: 'or-2', state: state('request', 'done', 'Done', 'verified'), answer: { state: state('answer', 'session_ended', 'Saved, session ended', 'verified') } },
  ],
  capabilities: [{ id: 'cap-1', state: state('capability', 'deprecated', 'Deprecated', 'reported') }],
});

test('conditionViews: each condition of the goal with its state and its proofs', () => {
  const conditions = conditionViews(board), goal = sampleJson().goal.value;
  assert.equal(conditions.length, goal.finished_when.length);
  assert.ok(conditions.length > 0);
  conditions.forEach((c, i) => {
    assert.equal(c.id, goal.finished_when[i].id);
    assert.equal(c.text, goal.finished_when[i].text);
    assert.equal(isReadState(c.state), true);
    assert.equal(c.provenBy.length, goal.finished_when[i].proven_by.length);
    for (const p of c.provenBy) assert.equal(isReadState(p.state), true);
  });
  const doc = sampleJson();
  doc.goal = { value: null, source: null, visibility: 'repository', missing: { key: 'no_goal_record', detail: 'no goal record on main' } };
  assert.deepEqual(conditionViews(readBoard(doc)), []);
});

test('readFleetStates refuses a document of another schema', () => {
  assert.equal(FLEET_SCHEMA, 'agent-fleet-hub/v1');
  assert.throws(() => readFleetStates({ ...fleetDoc(), schema: 'board/v1' }), BoardError);
  assert.throws(() => readFleetStates(null), BoardError);
});

test('readFleetStates: every state object of the document gets the words of states.json', () => {
  const doc = fleetDoc(), states = readFleetStates(doc, CURRENT);
  assert.equal(states.count, 9);
  assert.equal(states.evaluatedAt, '2027-01-07T09:10:00Z');
  const of = (s) => states.of(s);
  assert.equal(of(doc.entries[0].state).key, 'in-progress');
  assert.equal(of(doc.entries[0].state).source.kind, 'verified');
  assert.equal(of(doc.entries[2].state).label, 'Not proven');
  assert.equal(of(doc.requests[0].state).label, 'Received');
  assert.equal(of(doc.requests[1].state).label, 'Done');
  // The capability was reported, so it is Reported and not Deprecated: see the test of Reported below.
  assert.equal(of(doc.capabilities[0].state).label, 'Reported');
  for (const s of [doc.entries[0].state, doc.requests[0].state]) assert.equal(isReadState(of(s)), true);
});

test('readFleetStates: a reported value is never a state such as Done, and it is not counted', () => {
  const doc = fleetDoc();
  // A teammate wrote "done" for a request and "shipped" for a capability. Both values have a word in the map.
  doc.requests[1].state = state('request', 'done', 'Done', 'reported', { reported: { by: 'tm-quay', run: 'run 9', at: '2027-01-07T07:30:00Z' } });
  doc.capabilities[0].state = state('capability', 'shipped', 'Done', 'reported', { reported: { by: 'tm-pier', run: 'run 3', at: '2027-01-06T10:00:00Z' } });
  doc.entries[2].state = state('task', 'merged', 'Merged', 'reported', { reported: { by: 'tm-quay', run: 'run 9', at: '2027-01-07T07:31:00Z' } });
  const states = readFleetStates(doc, CURRENT);
  for (const [s, said, run] of [[doc.requests[1].state, 'done', 'run 9'], [doc.capabilities[0].state, 'done', 'run 3'], [doc.entries[2].state, 'merged', 'run 9']]) {
    const shown = states.of(s);
    assert.equal(shown.key, 'reported');
    assert.equal(shown.label, 'Reported');
    assert.deepEqual(shown.reasons[0], { key: 'stored_value', detail: said });
    assert.equal(shown.source.kind, 'reported');
    assert.equal(shown.source.run, run);
    assert.ok(shown.source.at);
    assert.equal(boardModule.isOnMain(shown.key), false);
    assert.equal(STATES[shown.key].counted, false);
    assert.doesNotMatch(html(StateSign, { state: shown }), /Done|Merged/);
  }
  // In a count of states it stands under Reported, never under Done.
  const counts = boardModule.countStates([{ state: states.of(doc.requests[1].state) }]);
  assert.equal(counts.done, 0);
  assert.equal(counts.reported, 1);
  // The last known state of a reported value is Reported too.
  const old = fleetDoc();
  old.entries[3].state.reported = { by: 'tm-quay', run: 'run 2', at: '2027-01-05T10:00:00Z' };
  old.entries[3].state.last_known = { value: 'done', name: 'Done', at: '2027-01-05T11:00:00Z' };
  assert.deepEqual(readFleetStates(old, CURRENT).of(old.entries[3].state).lastKnown, { key: 'reported', label: 'Reported', at: '2027-01-05T11:00:00Z' });
});

test('readFleetStates: Verified needs a source with a name and a time, and the verdict of the caller about the age', () => {
  const doc = fleetDoc();
  doc.entries[0].state.source = {};
  doc.requests[0].state.source = ref('', { as_of: '2027-01-07T09:10:00Z' });
  doc.requests[1].state.source = ref('requests', { as_of: null });
  doc.entries[2].state.source = ref('board:ferry-app', { as_of: 'this morning' });
  const states = readFleetStates(doc, CURRENT);
  for (const [s, key] of [[doc.entries[0].state, 'no_source'], [doc.requests[0].state, 'no_source'], [doc.requests[1].state, 'no_source_time'], [doc.entries[2].state, 'no_source_time']]) {
    const shown = states.of(s);
    assert.equal(shown.key, 'unknown', key);
    assert.equal(shown.reasons[0].key, key);
    assert.equal(shown.source.kind, 'unknown', key);
  }
  // Without a verdict nobody judged the age: Unknown, with what the document said as the last known state.
  const bare = fleetDoc(), unjudged = readFleetStates(bare);
  assert.equal(unjudged.age, null);
  const first = unjudged.of(bare.entries[0].state);
  assert.equal(first.key, 'unknown');
  assert.deepEqual(first.reasons, [{ key: 'age_not_known', detail: 'the age of the document is not known' }]);
  assert.deepEqual(first.lastKnown, { key: 'in-progress', label: 'In progress', at: '2027-01-07T09:10:00Z' });
  assert.equal(unjudged.of(bare.requests[1].state).key, 'unknown');
  // What was reported stays Reported: it never was a state.
  assert.equal(unjudged.of(bare.entries[1].state).key, 'reported');
  // A verdict "not current" gives Unknown with the time of the verdict.
  const stale = fleetDoc(), late = readFleetStates(stale, { age: { current: false, asOf: '2027-01-06T09:00:00Z' } });
  const second = late.of(stale.requests[1].state);
  assert.equal(second.key, 'unknown');
  assert.deepEqual(second.reasons, [{ key: 'document_old', detail: 'the document is not current' }]);
  assert.deepEqual(second.lastKnown, { key: 'done', label: 'Done', at: '2027-01-06T09:00:00Z' });
  for (const bad of [{ current: 'yes', asOf: '2027-01-07T09:10:00Z' }, { current: true }, 'current']) assert.throws(() => readFleetStates(fleetDoc(), { age: bad }), BoardError);
});

test('readFleetStates: what a teammate wrote is Reported, with who and when', () => {
  const doc = fleetDoc(), states = readFleetStates(doc, CURRENT);
  const entry = states.of(doc.entries[1].state), answer = states.of(doc.requests[0].answer.state);
  assert.equal(entry.label, 'Reported');
  assert.deepEqual(entry.reasons[0], { key: 'stored_value', detail: 'completed' });
  assert.equal(entry.source.kind, 'reported');
  assert.equal(entry.source.by, 'tm-quay');
  assert.equal(answer.label, 'Reported');
  assert.equal(answer.reasons[0].detail, 'delivered');
  assert.match(html(StateSign, { state: answer, showReason: true }), /Reported<small class="cfc-quiet">delivered<\/small>/);
  assert.match(html(SourceMark, { source: answer.source }), /<b>Reported<\/b> <time[^>]*>tm-pier, run 4, 7 Jan, 08:00 UTC<\/time>/);
  const ended = states.of(doc.requests[1].answer.state);
  assert.equal(ended.label, 'Saved');
  assert.equal(ended.reasons[0].detail, 'the session ended');
});

test('readFleetStates: a source with a problem gives Unknown with its reason and its last time', () => {
  const doc = fleetDoc(), old = readFleetStates(doc, CURRENT).of(doc.entries[3].state);
  assert.equal(old.key, 'unknown');
  assert.equal(old.reasons[0].detail, 'the board is older than 24 hours');
  assert.equal(old.source.kind, 'unknown');
  assert.equal(old.source.at, '2027-01-05T11:00:00Z');
  const lying = fleetDoc();
  lying.entries[0].state.source.problem = { code: 'QUEUE_UNREADABLE', detail: 'the queue cannot be read' };
  assert.equal(readFleetStates(lying).of(lying.entries[0].state).key, 'unknown');
});

test('readFleetStates: last_known of an old source stands beside Unknown, as for a board', () => {
  const doc = fleetDoc();
  // The value decides. A name that says something else is not used.
  doc.entries[3].state.last_known = { value: 'in_progress', name: 'Done', at: '2027-01-05T11:00:00Z' };
  const old = readFleetStates(doc, CURRENT).of(doc.entries[3].state);
  assert.equal(old.key, 'unknown');
  assert.deepEqual(old.lastKnown, { key: 'in-progress', label: 'In progress', at: '2027-01-05T11:00:00Z' });
  assert.match(html(StateSign, { state: old }), /Unknown<small class="cfc-quiet" data-last="">last known: In progress, 5 Jan, 11:00 UTC<\/small>/);
  // A state that is not Unknown shows no last known state, and a value that this version does not know is not shown, whatever its name says.
  const others = fleetDoc();
  others.entries[0].state.last_known = { value: 'queued', name: 'To do', at: '2027-01-05T11:00:00Z' };
  others.entries[3].state.last_known = { value: 'almost_done', name: 'In progress', at: '2027-01-05T11:00:00Z' };
  const states = readFleetStates(others, CURRENT);
  assert.equal(states.of(others.entries[0].state).lastKnown, null);
  assert.equal(states.of(others.entries[3].state).lastKnown, null);
  const noValue = fleetDoc();
  noValue.entries[3].state.last_known = { name: 'In progress', at: '2027-01-05T11:00:00Z' };
  assert.equal(readFleetStates(noValue).of(noValue.entries[3].state).lastKnown, null);
  const noTime = fleetDoc();
  noTime.entries[3].state.last_known = { value: 'in_progress', name: 'In progress', at: null };
  assert.equal(readFleetStates(noTime).of(noTime.entries[3].state).lastKnown, null);
});

test('readFleetStates: a value, a kind or a basis that this version does not know gives Unknown', () => {
  const doc = fleetDoc();
  doc.entries[0].state.value = 'parked';
  doc.entries[2].state.kind = 'constructor';
  doc.requests[0].state.basis = 'guessed';
  doc.requests[1].state.value = null;
  const states = readFleetStates(doc, CURRENT);
  assert.equal(states.of(doc.entries[0].state).reasons[0].key, 'value_not_known');
  assert.equal(states.of(doc.entries[2].state).key, 'unknown');
  assert.equal(states.of(doc.requests[0].state).reasons[0].key, 'basis_not_known');
  assert.equal(states.of(doc.requests[1].state).reasons[0].key, 'no_value');
});

test('readFleetStates: a state that is not part of the document is drawn as Unknown', () => {
  const doc = fleetDoc(), states = readFleetStates(doc, CURRENT);
  const copy = { ...doc.entries[0].state };
  assert.equal(states.of(copy).key, 'unknown');
  assert.equal(states.of(state('request', 'done', 'Done', 'verified')).key, 'unknown');
  assert.equal(states.of('done').key, 'unknown');
  assert.equal(states.of(null).key, 'unknown');
  assert.match(html(StateSign, { state: states.of(copy), showReason: true }), /Unknown<small class="cfc-quiet">not read from a board<\/small>/);
});

test('states.json: every value of the fleet map names a state that has words and a mark', () => {
  const file = JSON.parse(read('look/states.json'));
  for (const kind of ['task', 'entry', 'request', 'answer', 'capability']) {
    for (const [value, key] of Object.entries(file.fleet[kind])) assert.ok(STATES[key]?.label && STATES[key].mark, `${kind} ${value}`);
  }
  for (const word of ['Received', 'Reported', 'Deprecated', 'Saved', 'Applied', 'Expired']) assert.ok(Object.values(file.states).some((s) => s.label === word), word);
  assert.deepEqual([...file.order].sort(), Object.keys(file.states).sort());
});
