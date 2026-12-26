import assert from 'node:assert/strict';
import { test } from 'node:test';
import { asOf, board, boardModule, deliveries, html, parts, tasks } from './helpers.mjs';

const { DueDate, EmptyState, OldData, UnknownValue, DeliveryCard, ProjectRow, dueWords, historyWords, timeWord, dayDiff } = parts;
const source = boardModule.boardSource(board);
const due = (date, kind = 'due') => ({ date, kind, firstDate: null, moves: [], source });
const oldHost = { kind: 'unknown', source: 'host', run: null, at: '2026-12-25T09:10:00Z', missing: 'the host did not answer', thisMachineOnly: false };

test('days are counted from the time of the export', () => {
  assert.equal(dayDiff('2026-12-28', '2026-12-25T17:54:00Z'), 3);
  assert.equal(dayDiff('2027-01-05', '2026-12-25T17:54:00Z'), 11);
  assert.equal(dayDiff('soon', '2026-12-25'), null);
});

test('dueWords: the five keys of the date chip', () => {
  assert.deepEqual(dueWords('2026-12-20', asOf), { key: 'overdue', text: '5 days overdue' });
  assert.deepEqual(dueWords('2026-12-24', asOf), { key: 'overdue', text: '1 day overdue' });
  assert.deepEqual(dueWords('2026-12-25', asOf), { key: 'today', text: 'due today' });
  assert.deepEqual(dueWords('2026-12-26', asOf), { key: 'soon', text: 'due tomorrow' });
  assert.deepEqual(dueWords('2026-12-28', asOf), { key: 'soon', text: 'in 3 days' });
  assert.deepEqual(dueWords('2027-01-05', asOf), { key: 'later', text: '5 Jan 2027' });
  assert.deepEqual(dueWords(null, asOf), { key: 'none', text: 'No due date' });
});

test('dueWords: an estimate and a finished item are never overdue', () => {
  assert.deepEqual(dueWords('2026-12-22', asOf, 'estimate'), { key: 'later', text: 'Estimate: 3 days past' });
  assert.deepEqual(dueWords('2026-12-20', asOf, 'due', true), { key: 'later', text: '20 Dec' });
});

test('historyWords and timeWord', () => {
  assert.equal(historyWords('2026-12-18', 2, asOf), 'first 18 Dec, moved 2 times');
  assert.equal(historyWords('2026-12-18', 1, asOf), 'first 18 Dec, moved once');
  assert.equal(historyWords('2026-12-18', 0, asOf), '');
  assert.equal(timeWord('2026-12-25T17:54:00Z'), '25 Dec, 17:54 UTC');
  assert.equal(timeWord('2026-12-25T12:54:00-05:00'), '25 Dec, 12:54');
});

test('DueDate: overdue carries the mark and the word', () => {
  const out = html(DueDate, { due: due('2026-12-20'), asOf });
  assert.match(out, /^<span class="cfc-date" data-due="overdue"/);
  assert.match(out, /<i class="cfc-mark" data-state="overdue" aria-hidden="true"><\/i><time dateTime="2026-12-20">5 days overdue<\/time>/i);
});

test('DueDate: no date says so', () => {
  assert.match(html(DueDate, { due: null, asOf }), /^<span class="cfc-date" data-due="none">No due date<\/span>$/);
});

test('DueDate: a date that could not be read is Unknown with its reason', () => {
  const out = html(DueDate, { due: { date: null, kind: 'due', firstDate: null, moves: [], source: oldHost }, asOf });
  assert.match(out, /data-due="none"/);
  assert.match(out, />Unknown</);
  assert.match(out, /the host did not answer/);
});

test('DueDate: the first date and the moves show only when the date was moved', () => {
  const moved = html(DueDate, { due: deliveries[0].due, asOf, showHistory: true });
  assert.match(moved, /^<span class="cfc-due">/);
  assert.match(moved, /<small class="cfc-quiet">first 18 Dec, moved 2 times<\/small>/);
  assert.match(moved, /moved to 29 Dec: The payment provider changed its test account/);
  const never = html(DueDate, { due: deliveries[1].due, asOf, showHistory: true });
  assert.match(never, /^<span class="cfc-date" data-due="overdue"/);
  assert.doesNotMatch(never, /moved/);
  assert.doesNotMatch(html(DueDate, { due: deliveries[0].due, asOf }), /first 18 Dec/);
});

test('EmptyState: what is empty, why, and one button', () => {
  const out = html(EmptyState, { title: 'No tasks', text: 'No task matches the filters.', actionLabel: 'Clear filters', onAction: () => {} });
  assert.equal(out, '<div class="cfc-empty"><b>No tasks</b><p>No task matches the filters.</p><button type="button" class="cfc-btn" data-variant="primary">Clear filters</button></div>');
  assert.doesNotMatch(html(EmptyState, { title: 'No goal' }), /<button|<p>/);
});

test('OldData: names the source, its last time and the limit', () => {
  const out = html(OldData, { source: oldHost, limit: '1 hour' });
  assert.match(out, /^<div class="cfc-notice" role="status" data-old="">/);
  assert.match(out, /<b>Old data<\/b>host was last read 25 Dec, 09:10 UTC\. The limit is 1 hour\./);
  assert.match(html(OldData, { source: oldHost, form: 'inline' }), /^<span class="cfc-fresh" data-old=""><i class="cfc-mark" data-state="at-risk" aria-hidden="true"><\/i>old, host as of 25 Dec, 09:10 UTC<\/span>$/);
});

test('UnknownValue: the source and its last time after the word, the reason out of sight', () => {
  const out = html(UnknownValue, { reason: 'The host did not answer.', source: oldHost });
  assert.match(out, /^<span class="cfc-basis" data-basis="unknown" title="The host did not answer\.">/);
  assert.match(out, /<b>Unknown<\/b> host, last read 25 Dec, 09:10 UTC<span class="cfc-vh">\. The host did not answer\.<\/span>/);
  assert.match(html(UnknownValue, { reason: 'No source.' }), /<b>Unknown<\/b><span class="cfc-vh">/);
});

test('DeliveryCard: outcome, state, priority, due date with its history, and what is missing', () => {
  const out = html(DeliveryCard, { delivery: deliveries[0], asOf });
  assert.match(out, /^<article class="cfc-card cfc-delivery" data-next="" data-key="in-progress" aria-label="Delivery D-1">/);
  assert.match(out, /<h3>A traveller pays with a saved card<\/h3><span class="cfc-chip" data-line="">Next delivery<\/span>/);
  assert.match(out, /In progress/);
  assert.match(out, /data-v="high"/);
  assert.match(out, /first 18 Dec, moved 2 times/);
  assert.match(out, /<b class="cfc-label">Still missing<\/b>/);
  assert.match(out, /<li class="cfc-item">TSK-102 is Needs review<\/li>/);
  assert.match(out, /data-basis="verified"/);
});

test('DeliveryCard: a finished delivery lists nothing as missing and is not overdue', () => {
  const out = html(DeliveryCard, { delivery: deliveries[2], asOf });
  assert.doesNotMatch(out, /Still missing|Next delivery|data-next/);
  assert.match(out, /No due date/);
});

test('DeliveryCard: the outcome is a link with href and a button with onOpen', () => {
  assert.match(html(DeliveryCard, { delivery: deliveries[1], asOf, href: '#d-2' }), /<h3><a class="cfc-open" href="#d-2">The winter timetable is in the app<\/a><\/h3>/);
  assert.match(html(DeliveryCard, { delivery: deliveries[1], asOf, onOpen: () => {} }), /<h3><button type="button" class="cfc-open">/);
});

test('DeliveryCard: a delivery with a typed state is Unknown', () => {
  const typed = { ...deliveries[1], state: { ...deliveries[1].state, key: 'done' } };
  assert.match(html(DeliveryCard, { delivery: typed, asOf }), /data-key="unknown"/);
});

test('a count that comes with the data is shown as it is, and the part does not count again', () => {
  const counts = boardModule.countStates(tasks);
  // The board counts every task that is not cancelled; the row alone leaves Not proven and Unknown out.
  const given = html(ProjectRow, { name: 'Ferry app', counts, done: board.counts.done, total: board.counts.tasks, source, asOf });
  assert.match(given, new RegExp(`${board.counts.done} of ${board.counts.tasks} done`));
  assert.match(html(ProjectRow, { name: 'Ferry app', counts, done: 40, total: 41, source, asOf }), /40 of 41 done/);
  assert.match(html(DeliveryCard, { delivery: deliveries[0], asOf, tasks: { done: 3, of: 5 } }), /<span class="cfc-num">3 of 5 tasks done<\/span>/);
  assert.doesNotMatch(html(DeliveryCard, { delivery: deliveries[0], asOf }), /tasks done/);
  const column = html(parts.TaskBoard, { tasks: [tasks[0]], counts: { 'in-progress': 12 } });
  assert.match(column, /In progress<span class="cfc-count">12<\/span>/);
  assert.match(column, /To do<span class="cfc-count">0<\/span>/);
});

test('ProjectRow: counts as a bar with a name, the next delivery, and the age of the data', () => {
  const counts = boardModule.countStates(tasks);
  const out = html(ProjectRow, { name: 'Ferry app', counts, next: deliveries[0], source, asOf });
  assert.match(out, /^<div class="cfc-item cfc-project">/);
  assert.match(out, /role="img" aria-label="Ferry app: 1 Done, 1 Merged, 1 Ready to merge, 1 Needs review, 1 In progress, 1 To do, 1 On hold"/);
  assert.match(out, /<i data-k="done" style="--v:1" title="1 Done"><\/i><i data-k="merged" style="--v:1" title="1 Merged"><\/i>/);
  assert.match(out, /2 of 7 done/);
  assert.match(out, /1 Not proven, 1 Unknown, 1 Cancelled/);
  assert.match(out, /Next delivery: A traveller pays with a saved card/);
  assert.match(out, /<b>Verified<\/b>/);
});

test('ProjectRow: no task and no next delivery are said in words', () => {
  const out = html(ProjectRow, { name: 'Ferry site', counts: boardModule.countStates([]), source: oldHost, asOf });
  assert.match(out, /No next delivery/);
  assert.match(out, /No tasks/);
  assert.match(out, /0 of 0 done/);
  assert.match(out, /<b>Unknown<\/b>/);
});
