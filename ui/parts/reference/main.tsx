// The reference page: every part of cf-ui, drawn from one made-up board/v1 document.
import { StrictMode, useEffect, useState, type ReactNode } from 'react';
import { createRoot } from 'react-dom/client';
import sample from './sample-board.json' with { type: 'json' };
import sampleFleet from './sample-fleet.json' with { type: 'json' };
import { boardLeftOut, boardSource, conditionViews, countStates, deliveryViews, isOnMain, readBoard, readFleetStates, STATE_ORDER, taskViews } from '../../board/index.js';
import type { ShownState, Source, TaskView } from '../../board/index.js';
import {
  applyFilters,
  Command,
  DeliveryCard,
  DueDate,
  EmptyState,
  FilterBar,
  filterGroupsOf,
  LeftOutNote,
  OldData,
  Priority,
  ProjectRow,
  QueuePlace,
  QueueRow,
  ReportedNote,
  shownTotal,
  SidePanel,
  SourceMark,
  StateSign,
  TaskBoard,
  TaskList,
  UnknownValue,
  type Chosen,
  type GroupBy,
  type SortBy,
  type SortDirection,
} from '../src/index.js';

/** The time of the read, six minutes after the board was written. Without it, or without a verdict about the age, every state is Unknown. */
const READ_AT = '2026-12-25T18:00:00Z';
const board = readBoard(sample, { now: READ_AT });
const asOf = board.repository.as_of;
const tasks = taskViews(board);
const deliveries = deliveryViews(board);
const conditions = conditionViews(board);
/** The states that the sample board holds, in the order of states.json. */
const boardKeys = STATE_ORDER.filter((k) => tasks.some((t) => t.state.key === k));
/** The same board, read two days later: older than 24 hours. */
const oldTasks = taskViews(readBoard(structuredClone(sample), { now: '2026-12-27T17:54:00Z' }));
/** The caller of a page says whether the document of Agent Fleet is current. */
const fleet = readFleetStates(sampleFleet, { age: { current: true, asOf: sampleFleet.evaluated_at } });
/** The same board with one task that lacks its record status and one id that stands twice. Both are left out and named. */
const damagedJson = structuredClone(sample) as unknown as { tasks: Record<string, unknown>[] };
delete damagedJson.tasks[0]!.record_status;
damagedJson.tasks.push(structuredClone(damagedJson.tasks[1]!));
const damaged = readBoard(damagedJson, { now: READ_AT });
const fleetObjects = [...sampleFleet.entries, ...sampleFleet.requests, ...sampleFleet.requests.flatMap((r) => r.answers), ...sampleFleet.capabilities].map((x) => x.state);
const source = boardSource(board);
/** The board holds no queue. A tool that has one gives the places. */
const places: Record<string, number> = { 'TSK-103': 1, 'TSK-101': 2, 'TSK-104': 3 };
const oldHost: Source = { kind: 'unknown', source: 'host', run: null, at: '2026-12-25T09:10:00Z', missing: 'the host did not answer', thisMachineOnly: false };
/** Typed by hand, as an agent could. The part must not show it as Done. */
const typed = { key: 'done', label: 'Done', help: '', reasons: [], source, lastKnown: null } as ShownState;

interface Choice<T extends string> {
  value: T;
  label: string;
}

function Segments<T extends string>({ label, value, choices, onChange }: { label: string; value: T; choices: Choice<T>[]; onChange: (value: T) => void }) {
  return (
    <span className="cfc-seg" role="group" aria-label={label}>
      {choices.map((c) => <button type="button" key={c.value} aria-pressed={c.value === value} onClick={() => onChange(c.value)}>{c.label}</button>)}
    </span>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  const id = title.toLowerCase().replace(/[^a-z0-9]+/g, '-');
  return (
    <section aria-labelledby={id} className="cfc-stack">
      <h2 id={id} className="cfc-h3">{title}</h2>
      {children}
    </section>
  );
}

const firstOf = (key: string): TaskView => tasks.find((t) => t.state.key === key) ?? tasks[0]!;

function Page() {
  const [look, setLook] = useState('clear');
  const [mode, setMode] = useState<'light' | 'dark'>('light');
  const [density, setDensity] = useState('comfortable');
  const [text, setText] = useState('normal');
  const [motion, setMotion] = useState('system');
  const [chosen, setChosen] = useState<Chosen>({});
  const [groupBy, setGroupBy] = useState<GroupBy>('state');
  const [sort, setSort] = useState<{ by: SortBy; direction: SortDirection }>({ by: 'id', direction: 'ascending' });
  const [open, setOpen] = useState<TaskView | null>(null);

  useEffect(() => {
    const root = document.documentElement;
    root.setAttribute('data-cf-look', look);
    root.setAttribute('data-cf-theme', mode);
    root.setAttribute('data-cf-density', density);
    root.setAttribute('data-cf-text', text);
    root.setAttribute('data-cf-motion', motion);
  }, [look, mode, density, text, motion]);

  const shown = applyFilters(tasks, chosen);
  const next = deliveries.find((d) => d.next) ?? null;

  return (
    <div className="cfc-page">
      <main className="cfc-main">
        <header className="cfc-stack">
          <h1 className="cfc-h1">Parts of cf-ui</h1>
          <p className="cfc-lead">All names, tasks and dates are made up. They come from <code>sample-board.json</code>, a <code>board/v1</code> document.</p>
          <div className="cfc-row">
            <Segments label="Theme" value={look} onChange={setLook} choices={[{ value: 'clear', label: 'Clear' }, { value: 'mulberry', label: 'Mulberry' }, { value: 'almanac', label: 'Almanac' }, { value: 'console', label: 'Console' }, { value: 'ember', label: 'Ember' }]} />
            <Segments label="Appearance" value={mode} onChange={setMode} choices={[{ value: 'light', label: 'Light' }, { value: 'dark', label: 'Dark' }]} />
            <Segments label="Density" value={density} onChange={setDensity} choices={[{ value: 'compact', label: 'Compact' }, { value: 'comfortable', label: 'Comfortable' }, { value: 'spacious', label: 'Spacious' }]} />
            <Segments label="Text size" value={text} onChange={setText} choices={[{ value: 'small', label: 'Small' }, { value: 'normal', label: 'Normal' }, { value: 'large', label: 'Large' }, { value: 'larger', label: 'Larger' }]} />
            <Segments label="Animation" value={motion} onChange={setMotion} choices={[{ value: 'system', label: 'System' }, { value: 'off', label: 'Off' }]} />
          </div>
        </header>

        <Section title="State sign">
          <div className="cfc-row">{boardKeys.map((k) => <StateSign key={k} state={firstOf(k).state} />)}</div>
          <div className="cfc-row">{boardKeys.map((k) => <StateSign key={k} state={firstOf(k).state} form="chip" />)}</div>
          <div className="cfc-row"><StateSign state={firstOf('on-hold').state} showReason /></div>
          <p className="cfc-quiet">The same tasks from a board that is older than 24 hours:</p>
          <div className="cfc-row">{oldTasks.slice(0, 3).map((t) => <StateSign key={t.id} state={t.state} />)}</div>
          <p className="cfc-quiet">The conditions of the goal, from the same board:</p>
          <ul className="cfc-list">
            {conditions.map((c) => <li className="cfc-item" key={c.id}><span className="cfc-grow">{c.text}</span><StateSign state={c.state} /></li>)}
          </ul>
          <p className="cfc-quiet">States of a queue entry, a request, an answer and a capability, from a document of Agent Fleet:</p>
          <div className="cfc-row">{fleetObjects.map((s, i) => <StateSign key={i} state={fleet.of(s)} showReason />)}</div>
          <p className="cfc-quiet">A state that was typed and not read from a board is drawn as Unknown:</p>
          <div className="cfc-row"><StateSign state={typed} showReason /></div>
        </Section>

        <Section title="Source mark">
          <div className="cfc-row">
            <SourceMark source={source} />
            <SourceMark source={{ kind: 'reported', source: null, run: 'run 12', at: '2026-12-25T11:20:00-05:00', missing: null, thisMachineOnly: false }} />
            <SourceMark source={oldHost} />
          </div>
          <div className="cfc-row">
            <SourceMark source={source} short />
            <SourceMark source={oldHost} short />
          </div>
        </Section>

        <Section title="Reported note">
          <ReportedNote text="The payment provider answers slowly today. I try the refund again after 14:00." run="run 12" at="2026-12-25T11:20:00-05:00" />
          <ReportedNote text="Take the second offer for the printer." by="owner" at="2026-12-25T09:05:00-05:00" />
        </Section>

        <Section title="Queue entry">
          <div className="cfc-card">
            <QueueRow place={1} title={firstOf('ready-to-merge').title} entryId={firstOf('ready-to-merge').id} project="Ferry app" state={firstOf('ready-to-merge').state} priority={firstOf('ready-to-merge').priority} due={firstOf('ready-to-merge').due} asOf={asOf} people={firstOf('ready-to-merge').people} />
            {sampleFleet.entries.map((e) => <QueueRow key={e.id} place={e.place + 1} title={e.title} entryId={e.id} project={e.project} state={fleet.of(e.state)} asOf={asOf} />)}
          </div>
        </Section>

        <Section title="Command">
          <Command command={'agent-fleet ask answer --id or-ferry-1 --words "<your answer>"'} label="Answer the request" />
        </Section>

        <Section title="Priority and place in the queue">
          <div className="cfc-row">{(['critical', 'high', 'normal', 'low', 'none', 'unknown'] as const).map((p) => <Priority key={p} value={p} />)}</div>
          <div className="cfc-row"><QueuePlace place={1} /><QueuePlace place={12} /><QueuePlace place={null} /></div>
        </Section>

        <Section title="Due date">
          <div className="cfc-row">
            {deliveries.map((d) => <DueDate key={d.id} due={d.due} asOf={asOf} showHistory />)}
            <DueDate due={{ date: '2026-12-25', kind: 'due', firstDate: null, moves: [], source }} asOf={asOf} />
            <DueDate due={{ date: '2026-12-28', kind: 'due', firstDate: null, moves: [], source }} asOf={asOf} />
            <DueDate due={{ date: '2026-12-22', kind: 'estimate', firstDate: null, moves: [], source }} asOf={asOf} />
            <DueDate due={{ date: '2026-12-20', kind: 'due', firstDate: null, moves: [], source }} asOf={asOf} done />
            <DueDate due={{ date: null, kind: 'due', firstDate: null, moves: [], source: oldHost }} asOf={asOf} />
          </div>
        </Section>

        <Section title="Delivery card">
          <div className="cfc-cols" data-cols="3">{deliveries.map((d) => <DeliveryCard key={d.id} delivery={d} asOf={asOf} onOpen={() => undefined} />)}</div>
        </Section>

        <Section title="Project row">
          <div className="cfc-card">
            <div className="cfc-list">
              <ProjectRow name="Ferry app" counts={countStates(tasks)} next={next} source={source} asOf={asOf} href="#filter-bar-board-and-list" />
              <ProjectRow name="Ferry site" counts={countStates([])} next={null} source={oldHost} asOf={asOf} />
            </div>
          </div>
        </Section>

        <Section title="Filter bar, board and list">
          <FilterBar groups={filterGroupsOf(tasks)} chosen={chosen} onChange={setChosen} shown={shown.length} total={shownTotal(tasks)} />
          <Segments label="Group by" value={groupBy} onChange={setGroupBy} choices={[{ value: 'state', label: 'State' }, { value: 'priority', label: 'Priority' }, { value: 'epic', label: 'Epic' }]} />
          <TaskBoard tasks={shown} groupBy={groupBy} asOf={asOf} places={places} onOpen={setOpen} />
          <div className="cfc-card">
            <TaskList tasks={shown} asOf={asOf} places={places} sortBy={sort.by} sortDirection={sort.direction} onSort={(by, direction) => setSort({ by, direction })} onOpen={setOpen} />
          </div>
        </Section>

        <Section title="Side panel">
          <div className="cfc-row"><button type="button" className="cfc-btn" onClick={() => setOpen(firstOf('in-progress'))}>Open a task</button></div>
          <SidePanel open={open !== null} onClose={() => setOpen(null)} title={open?.title ?? ''}>
            {open ? (
              <>
                <div className="cfc-row"><span className="cfc-mono">{open.id}</span><StateSign state={open.state} /><Priority value={open.priority} /></div>
                <SourceMark source={open.state.source} />
                <DueDate due={open.due} asOf={asOf} done={isOnMain(open.state.key)} />
                <ul className="cfc-list">{open.state.reasons.map((r) => <li className="cfc-item" key={r.key + r.detail}>{r.detail}</li>)}</ul>
              </>
            ) : null}
          </SidePanel>
        </Section>

        <Section title="Empty, old and unknown">
          <EmptyState title="No goal" text="This repository has no goal record on main." />
          <EmptyState title="No tasks" text="No task matches the filters." actionLabel="Clear filters" onAction={() => setChosen({})} />
          <LeftOutNote items={boardLeftOut(damaged)} />
          <p className="cfc-quiet">{`The rest of that board stays: ${taskViews(damaged).length} of ${tasks.length} tasks.`}</p>
          <OldData source={oldHost} limit="1 hour" />
          <div className="cfc-row"><OldData source={oldHost} form="inline" /><UnknownValue reason="The host did not answer." source={oldHost} /><UnknownValue reason="This version of the export has no source for the names of people." /></div>
        </Section>
      </main>
    </div>
  );
}

createRoot(document.getElementById('root')!).render(<StrictMode><Page /></StrictMode>);
