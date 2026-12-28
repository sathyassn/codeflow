import assert from 'node:assert/strict';
import { test } from 'node:test';
import { board, boardModule, html, parts, sampleJson, task } from './helpers.mjs';

const { StateSign, SourceMark, ReportedNote, Priority, QueuePlace } = parts;
const source = boardModule.boardSource(board);

test('StateSign: mark and word, the mark hidden from a screen reader', () => {
  const out = html(StateSign, { state: task('TSK-102').state });
  assert.match(out, /^<span class="cfc-st" data-key="needs-review"/);
  assert.match(out, /<i class="cfc-mark" data-state="needs-review" aria-hidden="true"><\/i>Needs review/);
});

test('StateSign: the chip carries the state for its colour', () => {
  const out = html(StateSign, { state: task('TSK-106').state, form: 'chip' });
  assert.match(out, /^<span class="cfc-chip" data-state="done" data-key="done"/);
});

test('StateSign: a mark always has its word beside it, for every state and form', () => {
  for (const t of boardModule.taskViews(board)) {
    for (const form of ['sign', 'chip', 'mark']) {
      const out = html(StateSign, { state: t.state, form });
      assert.match(out, new RegExp(`<i class="cfc-mark"[^>]*aria-hidden="true"></i>${t.state.label}`), `${t.id} ${form}`);
    }
  }
});

test('StateSign: showReason adds the first reason of the export', () => {
  assert.match(html(StateSign, { state: task('TSK-105').state, showReason: true }), /waiting for TSK-104/);
  assert.doesNotMatch(html(StateSign, { state: task('TSK-105').state }), /waiting for TSK-104/);
});

test('StateSign: a state typed by hand is drawn as Unknown, never as its typed word', () => {
  const typed = { key: 'done', label: 'Done', help: 'typed', reasons: [], source };
  const out = html(StateSign, { state: typed, showReason: true });
  assert.match(out, /data-key="unknown"/);
  assert.match(out, /Unknown/);
  assert.match(out, /not read from a board/);
  assert.doesNotMatch(out, /Done/);
  const copy = { ...task('TSK-106').state };
  assert.match(html(StateSign, { state: copy }), /data-key="unknown"/);
});

test('StateSign: the two states that share the unknown mark keep their own words', () => {
  assert.match(html(StateSign, { state: task('TSK-107').state }), /data-state="unknown"[^>]*><\/i>Not proven/);
  assert.match(html(StateSign, { state: task('TSK-108').state }), /data-state="inactive"[^>]*><\/i>Cancelled/);
});

test('SourceMark: verified shows the source and the time written in the export', () => {
  const out = html(SourceMark, { source });
  assert.match(out, /^<span class="cfc-basis" data-basis="verified"/);
  assert.match(out, /<i class="cfc-mark" data-basis="verified" aria-hidden="true"><\/i><b>Verified<\/b>/);
  assert.match(out, /<time dateTime="2026-12-25T17:54:00Z">Git and host, 25 Dec, 17:54 UTC<\/time>/i);
});

test('SourceMark: reported shows the run and the time', () => {
  const out = html(SourceMark, { source: { kind: 'reported', source: null, run: 'run 12', at: '2026-12-25T11:20:00-05:00', missing: null, thisMachineOnly: false } });
  assert.match(out, /data-basis="reported"/);
  assert.match(out, /<b>Reported<\/b>/);
  assert.match(out, /run 12, 25 Dec, 11:20</);
});

test('SourceMark: unknown uses the unknown mark and names the source with its last time', () => {
  const out = html(SourceMark, { source: { kind: 'unknown', source: 'host', run: null, at: '2026-12-25T09:10:00Z', missing: 'the host did not answer', thisMachineOnly: false } });
  assert.match(out, /<i class="cfc-mark" data-state="unknown" aria-hidden="true"><\/i><b>Unknown<\/b>/);
  assert.match(out, /host, last read 25 Dec, 09:10 UTC/);
  assert.match(out, /title="[^"]*the host did not answer/);
});

test('SourceMark: the short form keeps the word and moves the rest out of sight', () => {
  const out = html(SourceMark, { source, short: true });
  assert.match(out, /<b>Verified<\/b><span class="cfc-vh">Git and host, 25 Dec, 17:54 UTC<\/span>/);
  assert.doesNotMatch(out, /<time/);
});

test('ReportedNote: the text of an agent stands under Reported, with run and time', () => {
  const out = html(ReportedNote, { text: 'Everything is done & merged', run: 'run 7', at: '2026-12-25T11:20:00Z' });
  assert.match(out, /^<div class="cfc-reported"><p>Everything is done &amp; merged<\/p>/);
  assert.match(out, /data-basis="reported"/);
  assert.match(out, /<b>Reported<\/b>/);
  assert.match(out, /run 7, 25 Dec, 11:20 UTC/);
  assert.doesNotMatch(out, /cfc-st|cfc-chip|data-state/);
});

test('ReportedNote: it names who wrote it, also when no run did', () => {
  const person = html(ReportedNote, { text: 'Take the second offer.', by: 'owner', at: '2026-12-25T11:20:00Z' });
  assert.match(person, /<b>Reported<\/b> <time[^>]*>owner, 25 Dec, 11:20 UTC<\/time>/);
  const teammate = html(ReportedNote, { text: 'The printer is ordered.', by: 'pier-ops', run: 'run 7', at: '2026-12-25T11:20:00Z' });
  assert.match(teammate, /pier-ops, run 7, 25 Dec, 11:20 UTC/);
});

test('Priority: each value has its word, and an unknown value is Unknown', () => {
  assert.equal(html(Priority, { value: 'high' }), '<span class="cfc-pri" data-v="high" title="Priority: High">High</span>');
  assert.match(html(Priority, { value: 'none' }), /data-v="none"[^>]*>No priority</);
  assert.match(html(Priority, { value: 'unknown' }), /data-v="unknown"[^>]*>Unknown</);
  assert.match(html(Priority, { value: 'p1' }), /data-v="unknown"/);
});

test('StateSign: on an old board it shows Unknown and the last known state with its time', () => {
  const old = boardModule.readBoard(sampleJson(), { now: '2026-12-27T09:00:00Z' });
  const state = boardModule.taskViews(old).find((t) => t.id === 'TSK-106').state;
  const out = html(StateSign, { state });
  assert.match(out, /^<span class="cfc-st" data-key="unknown"/);
  assert.match(out, /<i class="cfc-mark" data-state="unknown" aria-hidden="true"><\/i>Unknown<small class="cfc-quiet" data-last="">last known: Done, 25 Dec, 17:54 UTC<\/small>/);
  assert.doesNotMatch(html(StateSign, { state: task('TSK-106').state }), /last known/);
});

test('Priority: the word is never left out', () => {
  assert.match(html(Priority, { value: 'critical', short: true }), /data-v="critical"[^>]*>Critical</);
});

test('QueuePlace: a place, and the words for no place', () => {
  assert.equal(html(QueuePlace, { place: 1 }), '<span class="cfc-place" title="Place in the queue: 1">#1</span>');
  assert.match(html(QueuePlace, { place: null }), /Not in the queue/);
  assert.match(html(QueuePlace, { place: 0 }), /Not in the queue/);
});
