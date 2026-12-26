// Reads a board/v1 document and maps its values to what the parts draw.
// The map is ui/look/states.json. Nothing here calculates a state: the export did that.
import statesFile from '../look/states.json' with { type: 'json' };
import type {
  Board,
  BoardDue,
  BoardEpic,
  BoardTask,
  Calculated,
  ConditionView,
  DeliveryView,
  DueView,
  Fact,
  FleetStates,
  PriorityValue,
  Reason,
  ShownState,
  Source,
  StateCounts,
  StateKey,
  TaskView,
} from './types.js';

export type * from './types.js';

interface StateWords {
  label: string;
  help: string;
  mark: string;
  counted: boolean;
}

/** The state keys with their words, in the order of a bar. */
export const STATES = statesFile.states as Record<StateKey, StateWords>;
export const STATE_ORDER = statesFile.order as StateKey[];
export const PRIORITIES = statesFile.priority as Record<PriorityValue, { label: string; rank: number }>;
export const SOURCES = statesFile.source as Record<Source['kind'], { label: string; help: string }>;
const FROM_BOARD = statesFile.board as Record<string, StateKey>;
const FROM_FLEET = statesFile.fleet as unknown as Record<string, Record<string, string>>;
/** The schema of a document that `readFleetStates` accepts. */
export const FLEET_SCHEMA = 'agent-fleet-hub/v1';

/** The entry of a map for a key that the map holds itself. A name such as "constructor" finds nothing. */
const own = <T>(map: Record<string, T> | undefined, key: string): T | undefined => (map !== undefined && Object.hasOwn(map, key) ? map[key] : undefined);

export class BoardError extends Error {
  override name = 'BoardError';
}

const STAMP_FIELDS = ['commit', 'branch', 'commit_time', 'as_of', 'uncommitted_changes', 'main', 'shallow', 'codeflow_version', 'codeflow_source', 'mode', 'host', 'people'] as const;

const isObject = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);

/** A board older than this many hours gives no state: each state is Unknown, with the last known state beside it. */
export const BOARD_OLD_HOURS = 24;

export interface ReadOptions {
  /** ISO time of the read, from the program that sends the board. Without it no age is checked: the browser's clock is never used. */
  now?: string;
  /**
   * The verdict of the caller about the age: whether the board is current, and the time that its age counts from.
   * With it the reader calculates no age of its own, and `now` is not used. A page then has one rule for the age, the one of its caller.
   */
  age?: { current: boolean; asOf: string };
  /** The name of the project that this board belongs to. Each task view carries it, so that two boards can both hold a TSK-102. */
  project?: string;
}

const READ = new WeakMap<object, { now: string | null; age: { current: boolean; asOf: string } | null; project: string | null }>();

/** The key of a task among the tasks of all projects: "project/TSK-102", or the id alone for a board that was read without a project. */
export const taskKey = (task: { id: string; project?: string | null }): string => (task.project ? `${task.project}/${task.id}` : task.id);

/**
 * The age of a board at the time of its read. `asOf` is the time the age counts from.
 * With a verdict of the caller, `old` is that verdict and `hours` is `null`: nothing is calculated.
 * Without one, `hours` counts from `repository.as_of` to `now`, and is `null` when `readBoard` got no `now`.
 */
export function boardAge(board: Board): { hours: number | null; old: boolean; asOf: string } {
  const read = READ.get(board), asOf = board.repository.as_of;
  if (read?.age) return { hours: null, old: !read.age.current, asOf: read.age.asOf };
  const now = read?.now ?? null;
  if (now === null) return { hours: null, old: false, asOf };
  const hours = (Date.parse(now) - Date.parse(asOf)) / 3_600_000;
  // A time that cannot be read counts as old.
  return Number.isFinite(hours) ? { hours, old: hours > BOARD_OLD_HOURS, asOf } : { hours: null, old: true, asOf };
}

/** Accepts a parsed JSON value. Refuses anything that is not a board/v1 document with a full stamp. */
export function readBoard(json: unknown, options: ReadOptions = {}): Board {
  if (!isObject(json)) throw new BoardError('not a board document: the value is no object');
  if (json.schema !== 'board/v1') throw new BoardError(`not a board/v1 document: schema is ${JSON.stringify(json.schema)}`);
  const stamp = json.repository;
  if (!isObject(stamp)) throw new BoardError('board/v1: the repository stamp is missing');
  for (const field of STAMP_FIELDS) {
    if (!(field in stamp)) throw new BoardError(`board/v1: the stamp field ${field} is missing`);
  }
  if (typeof stamp.as_of !== 'string') throw new BoardError('board/v1: the stamp field as_of is no text');
  for (const list of ['epics', 'tasks', 'sources'] as const) {
    if (!Array.isArray(json[list])) throw new BoardError(`board/v1: ${list} is no list`);
  }
  if (!isObject(json.goal)) throw new BoardError('board/v1: goal is missing');
  if (options.now !== undefined && !Number.isFinite(Date.parse(options.now))) throw new BoardError(`the time of the read is no ISO time: ${JSON.stringify(options.now)}`);
  const age = options.age;
  if (age !== undefined && (!isObject(age) || typeof age.current !== 'boolean' || typeof age.asOf !== 'string' || !Number.isFinite(Date.parse(age.asOf)))) {
    throw new BoardError('the verdict about the age needs current (true or false) and asOf (an ISO time)');
  }
  READ.set(json, { now: options.now ?? null, age: age ? { current: age.current, asOf: age.asOf } : null, project: options.project || null });
  return json as unknown as Board;
}

// ---------- sources

const made = new WeakSet<object>();

/** True for a state that came from this module, and so from a board. */
export const isReadState = (state: unknown): state is ShownState => typeof state === 'object' && state !== null && made.has(state);

const source = (kind: Source['kind'], from: string | null, at: string | null, missing: string | null = null, thisMachineOnly = false): Source => ({ kind, source: from, run: null, at, missing, thisMachineOnly });

/** The source of the whole document: Git and the records, read at `repository.as_of`. */
export function boardSource(board: Board): Source {
  const from = board.repository.mode === 'online' ? 'Git and host' : 'Git';
  return source('verified', from, board.repository.as_of);
}

const SOURCE_WORDS: [string, string][] = [['record:', 'record'], ['git', 'Git'], ['host', 'host'], ['gate-runs', 'test runs']];
const sourceWord = (id: string | null): string | null => {
  if (!id) return null;
  for (const [start, word] of SOURCE_WORDS) if (id.startsWith(start)) return word;
  return id;
};

function factSource<T>(fact: Fact<T>, board: Board): Source {
  const from = sourceWord(fact.source), at = board.repository.as_of, local = fact.visibility === 'this_machine';
  if (fact.value === null) return source('unknown', from, at, fact.missing?.detail ?? 'no reason given', local);
  return source('verified', from, at, null, local);
}

function shown(key: StateKey, reasons: readonly Reason[], from: Source, lastKnown: ShownState['lastKnown'] = null): ShownState {
  const words = STATES[key];
  const state: ShownState = Object.freeze({ key, label: words.label, help: words.help, reasons, source: from, lastKnown });
  made.add(state);
  return state;
}

/** The state a part draws when it was handed something that no board gave. */
export function unreadState(): ShownState {
  return shown('unknown', [{ key: 'not_read_from_board', detail: 'not read from a board' }], source('unknown', null, null, 'not read from a board'));
}

/** On an old board the state is Unknown. What the board said stays beside it as the last known state, with the time of the board. */
function aged(state: ShownState, board: Board): ShownState {
  const age = boardAge(board);
  if (!age.old) return state;
  // With a verdict of the caller the limit is the caller's, so the sentence names no number of hours.
  const at = age.asOf, detail = READ.get(board)?.age ? 'the board is not current' : `the board is older than ${BOARD_OLD_HOURS} hours`;
  return shown('unknown', [{ key: 'board_old', detail }], source('unknown', state.source.source, at, detail), { key: state.key, label: state.label, at });
}

const fromResult = (result: Calculated<string> | null, notProven: boolean, board: Board): ShownState => aged(calculated(result, notProven, board), board);

function calculated(result: Calculated<string> | null, notProven: boolean, board: Board): ShownState {
  const ok = boardSource(board);
  if (result === null) return shown('cancelled', [{ key: 'record_cancelled', detail: 'the record says cancelled' }], ok);
  if (notProven) return shown('done-merge-not-recorded', result.reasons, ok);
  const key = own(FROM_BOARD, result.value);
  if (!key) {
    const detail = `value not known to this version: ${result.value}`;
    return shown('unknown', [{ key: 'value_not_known', detail }, ...result.reasons], source('unknown', ok.source, ok.at, detail));
  }
  if (key === 'unknown') return shown('unknown', result.reasons, source('unknown', ok.source, ok.at, result.reasons[0]?.detail ?? 'the export gives no reason'));
  return shown(key, result.reasons, ok);
}

/** True for the two states of work that is on main: Done and Merged. */
export const isOnMain = (key: StateKey): boolean => key === 'done' || key === 'merged';

/**
 * Merged: the export proved the work on main (`state` is `done`) and the record does not say `complete` yet.
 * Both facts come from the board. A record status that the board could not read leaves the state at Done.
 */
export function taskState(task: BoardTask, board: Board): ShownState {
  const state = calculated(task.state, task.not_proven === true, board), record = task.record_status.value;
  if (state.key !== 'done' || record === null || record === 'complete') return aged(state, board);
  return aged(shown('merged', [...state.reasons, { key: 'record_open', detail: `the record says ${record}` }], state.source), board);
}
export const epicState = (epic: BoardEpic, board: Board): ShownState => fromResult(epic.state, false, board);

// ---------- views

const PRIORITY_VALUES = new Set(['critical', 'high', 'normal', 'low']);
function priorityOf(value: string | null, missingKey: string | null): PriorityValue {
  if (value !== null) return PRIORITY_VALUES.has(value) ? (value as PriorityValue) : 'unknown';
  return missingKey === 'no_record_priority' ? 'none' : 'unknown';
}

function dueOfDelivery(due: BoardDue | null, board: Board): DueView | null {
  if (!due) return null;
  return { date: due.current, kind: 'due', firstDate: due.first, moves: due.moves, source: source('verified', 'record', board.repository.as_of) };
}

function dueOfEpic(epic: BoardEpic | undefined, board: Board): DueView | null {
  if (!epic || epic.target_date.value === null) return null;
  return { date: epic.target_date.value, kind: 'due', firstDate: null, moves: [], source: factSource(epic.target_date, board) };
}

/** One view for each task, sorted by id. */
export function taskViews(board: Board): TaskView[] {
  const epics = new Map(board.epics.map((e) => [e.id, e]));
  const states = new Map(board.tasks.map((t) => [t.id, taskState(t, board)]));
  const names = board.repository.people.value?.names_allowed === true;
  const project = READ.get(board)?.project ?? null, asOf = board.repository.as_of;
  return board.tasks
    .map((t): TaskView => ({
      id: t.id,
      project,
      asOf,
      title: t.title,
      epic: t.epic,
      state: states.get(t.id)!,
      priority: priorityOf(t.priority.value, t.priority.missing?.key ?? null),
      people: names ? (t.people.value ?? []) : null,
      due: t.epic ? dueOfEpic(epics.get(t.epic), board) : null,
      waitingFor: t.depends_on.filter((id) => { const s = states.get(id), key = s?.lastKnown?.key ?? s?.key; return key === undefined || !isOnMain(key); }),
      blockers: t.blockers.value ?? [],
      mergedAt: t.facts.merge_on_main.value?.time ?? null,
    }))
    .sort((a, b) => a.id.localeCompare(b.id, 'en', { numeric: true }));
}

/** The deliveries of the goal, in the order of the record. Empty when the board has no goal. */
export function deliveryViews(board: Board): DeliveryView[] {
  const goal = board.goal.value;
  if (!goal) return [];
  const next = goal.next_delivery.value;
  return goal.deliveries.map((d) => ({
    id: d.id,
    outcome: d.outcome,
    priority: priorityOf(d.priority, null),
    due: dueOfDelivery(d.due, board),
    state: fromResult(d.state, false, board),
    scope: d.scope,
    stillMissing: stillMissing(d.state.reasons),
    next: d.id === next,
  }));
}

const stillMissing = (reasons: readonly Reason[]): string[] => reasons.filter((r) => r.key === 'proof_not_done' || r.key === 'proof_unknown').map((r) => r.detail);

/** The conditions of the goal (`finished_when`), in the order of the record. Empty when the board has no goal. */
export function conditionViews(board: Board): ConditionView[] {
  const goal = board.goal.value;
  if (!goal) return [];
  return goal.finished_when.map((c) => ({
    id: c.id,
    text: c.text,
    state: fromResult(c.state, false, board),
    provenBy: c.proven_by.map((p) => ({ proof: p.proof, state: fromResult(p.state, false, board) })),
    stillMissing: stillMissing(c.state.reasons),
  }));
}

// ---------- a document of Agent Fleet

const text = (v: unknown): string | null => (typeof v === 'string' && v !== '' ? v : null);

/** A state object as the Rust program writes it: kind, value, name, basis, reasons, reported and source. */
const isFleetState = (v: Record<string, unknown>): boolean =>
  typeof v.kind === 'string' && typeof v.basis === 'string' && typeof v.name === 'string' && 'value' in v && Array.isArray(v.reasons) && isObject(v.source);

function fleetState(s: Record<string, unknown>): ShownState {
  const ref = s.source as Record<string, unknown>, from = text(ref.id), at = text(ref.as_of), last = text(ref.last_good);
  const problem = isObject(ref.problem) ? (text(ref.problem.detail) ?? text(ref.problem.code) ?? 'the source has a problem') : null;
  const reasons: Reason[] = (s.reasons as unknown[]).filter(isObject).map((r) => ({ key: String(r.key), detail: String(r.detail) }));
  const unknown = (key: string, detail: string): ShownState => shown('unknown', [{ key, detail }, ...reasons], source('unknown', from, last ?? at, detail));
  // A source with a problem never backs a state, whatever the object says beside it.
  // `last_known` holds value, name and at. The value decides which state it was, by the same map as a state; the name of the document is not used.
  // It is shown only when this version knows the value and the time is given.
  const then = isObject(s.last_known) ? s.last_known : {}, thenAt = text(then.at);
  const thenKey = own(own(FROM_FLEET, String(s.kind)), text(then.value) ?? '') as StateKey | undefined;
  const lastKnown = thenKey !== undefined && Object.hasOwn(STATES, thenKey) && thenAt !== null ? { key: thenKey, label: STATES[thenKey].label, at: thenAt } : null;
  if (problem !== null) return shown('unknown', reasons.length > 0 ? reasons : [{ key: 'source_problem', detail: problem }], source('unknown', from, last ?? at, problem), lastKnown);
  if (s.basis === 'unknown') return shown('unknown', reasons, source('unknown', from, last ?? at, reasons[0]?.detail ?? 'the document gives no reason'), lastKnown);
  const kind = s.kind as string, value = text(s.value);
  if (value === null) return unknown('no_value', 'the document gives no value');
  const key = own(own(FROM_FLEET, kind), value) as StateKey | undefined;
  if (key === undefined || !Object.hasOwn(STATES, key)) return unknown('value_not_known', `value not known to this version: ${kind} ${value}`);
  const detail = own(own(FROM_FLEET.detail as unknown as Record<string, Record<string, string>>, kind), value);
  const all = detail ? [{ key: 'stored_value', detail }, ...reasons] : reasons;
  if (s.basis === 'reported') {
    const who = isObject(s.reported) ? s.reported : {};
    return shown(key, all, { kind: 'reported', source: from, by: text(who.by), run: text(who.run), at: text(who.at), missing: null, thisMachineOnly: false });
  }
  if (s.basis !== 'verified') return unknown('basis_not_known', `basis not known to this version: ${String(s.basis)}`);
  if (key === 'unknown') return shown('unknown', all, source('unknown', from, at, all[0]?.detail ?? 'the document gives no reason'));
  return shown(key, all, source('verified', from, at));
}

/**
 * Reads the states of one document of Agent Fleet. The Rust program calculated them; this function only gives each one its words.
 * It refuses a document of another schema. `of` knows the state objects of this document only: a copy or a typed object gives Unknown.
 */
export function readFleetStates(json: unknown): FleetStates {
  if (!isObject(json)) throw new BoardError('not a document of Agent Fleet: the value is no object');
  if (json.schema !== FLEET_SCHEMA) throw new BoardError(`not a ${FLEET_SCHEMA} document: schema is ${JSON.stringify(json.schema)}`);
  const states = new WeakMap<object, ShownState>();
  let count = 0;
  const walk = (v: unknown): void => {
    if (Array.isArray(v)) { v.forEach(walk); return; }
    if (!isObject(v)) return;
    if (isFleetState(v)) { states.set(v, fleetState(v)); count += 1; return; }
    Object.values(v).forEach(walk);
  };
  walk(json);
  return {
    schema: FLEET_SCHEMA,
    evaluatedAt: text(json.evaluated_at),
    count,
    of: (state) => (typeof state === 'object' && state !== null ? states.get(state) : undefined) ?? unreadState(),
  };
}

/** One number for each state key. The caller decides which keys count as work: see `counted` in STATES. */
export function countStates(tasks: readonly TaskView[]): StateCounts {
  const counts = Object.fromEntries(STATE_ORDER.map((k) => [k, 0])) as StateCounts;
  for (const t of tasks) counts[isReadState(t.state) ? t.state.key : 'unknown'] += 1;
  return counts;
}
