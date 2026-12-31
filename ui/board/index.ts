// Reads a board/v1 document and maps its values to what the parts draw.
// The map is ui/look/states.json. Nothing here calculates a state: the export did that.
// The reader only takes a word back: Done and Merged need the merge in the same document, and every state needs a source that was read and a verdict about its age.
import statesFile from '../look/states.json' with { type: 'json' };
import type {
  AgeVerdict,
  Board,
  BoardCondition,
  BoardDelivery,
  BoardDue,
  BoardEpic,
  BoardGoal,
  BoardTask,
  Calculated,
  ConditionView,
  DeliveryView,
  DueView,
  Fact,
  FleetStates,
  LeftOut,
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
const text = (v: unknown): string | null => (typeof v === 'string' && v !== '' ? v : null);
const isString = (v: unknown): boolean => typeof v === 'string';
const isTime = (v: unknown): v is string => typeof v === 'string' && Number.isFinite(Date.parse(v));
const texts = (v: unknown): boolean => Array.isArray(v) && v.every(isString);
const isReason = (v: unknown): boolean => isObject(v) && typeof v.key === 'string' && typeof v.detail === 'string';
const isResult = (v: unknown): boolean => isObject(v) && typeof v.value === 'string' && Array.isArray(v.reasons) && v.reasons.every(isReason);
const isFact = (v: unknown, ok: (value: unknown) => boolean): boolean =>
  isObject(v) && 'value' in v && (v.value === null || ok(v.value)) && (v.source === null || v.source === undefined || typeof v.source === 'string') && (v.missing === null || v.missing === undefined || isReason(v.missing));
const isMerge = (v: unknown): boolean => isObject(v) && typeof v.commit === 'string' && typeof v.time === 'string';
const isProof = (v: unknown): boolean => isObject(v) && typeof v.proof === 'string' && isResult(v.state);
const isMove = (v: unknown): boolean => isObject(v) && typeof v.to === 'string' && typeof v.reason === 'string';
const isDue = (v: unknown): boolean => isObject(v) && typeof v.first === 'string' && typeof v.current === 'string' && Array.isArray(v.moves) && v.moves.every(isMove);
const isVerdict = (v: unknown): v is AgeVerdict => isObject(v) && typeof v.current === 'boolean' && isTime(v.asOf);

// ---------- the form of a row. Each function names the first fault of a row, or gives `null`.

const NO_OBJECT = 'the row is no object', NO_ID = 'the id is missing', OTHER_FORM = 'is missing or has another form';

function taskFault(t: unknown): string | null {
  if (!isObject(t)) return NO_OBJECT;
  if (text(t.id) === null) return NO_ID;
  if (typeof t.title !== 'string') return 'title is no text';
  if (t.epic !== null && typeof t.epic !== 'string') return 'epic is no text';
  const facts: [string, (value: unknown) => boolean][] = [['record_status', isString], ['priority', isString], ['blockers', texts], ['people', texts]];
  for (const [field, ok] of facts) if (!isFact(t[field], ok)) return `${field} ${OTHER_FORM}`;
  if (!texts(t.depends_on)) return 'depends_on is no list of ids';
  const proof = isObject(t.facts) ? t.facts.merge_on_main : undefined;
  if (!isFact(proof, isMerge)) return `facts.merge_on_main ${OTHER_FORM}`;
  if (!isResult(t.on_main)) return `on_main ${OTHER_FORM}`;
  if (typeof t.not_proven !== 'boolean') return 'not_proven is not true or false';
  if (t.state !== null && !isResult(t.state)) return `state ${OTHER_FORM}`;
  return null;
}

function epicFault(e: unknown): string | null {
  if (!isObject(e)) return NO_OBJECT;
  if (text(e.id) === null) return NO_ID;
  if (typeof e.title !== 'string') return 'title is no text';
  if (!texts(e.tasks)) return 'tasks is no list of ids';
  if (!isFact(e.target_date, isString)) return `target_date ${OTHER_FORM}`;
  if (e.state !== null && !isResult(e.state)) return `state ${OTHER_FORM}`;
  return null;
}

function deliveryFault(d: unknown): string | null {
  if (!isObject(d)) return NO_OBJECT;
  if (text(d.id) === null) return NO_ID;
  if (typeof d.outcome !== 'string') return 'outcome is no text';
  if (typeof d.priority !== 'string') return 'priority is no text';
  if (d.due !== null && !isDue(d.due)) return 'due has another form';
  if (!texts(d.scope)) return 'scope is no list of ids';
  if (!Array.isArray(d.proven_by) || !d.proven_by.every(isProof)) return 'proven_by is no list of proofs';
  if (!isResult(d.state)) return `state ${OTHER_FORM}`;
  return null;
}

function conditionFault(c: unknown): string | null {
  if (!isObject(c)) return NO_OBJECT;
  if (text(c.id) === null) return NO_ID;
  if (typeof c.text !== 'string') return 'text is no text';
  if (!Array.isArray(c.proven_by) || !c.proven_by.every(isProof)) return 'proven_by is no list of proofs';
  if (!isResult(c.state)) return `state ${OTHER_FORM}`;
  return null;
}

/** Keeps the rows that have no fault and an id of their own. Every other row is named in `out` and left out, so that the rest of the board stays. */
function sift<T>(rows: readonly unknown[], kind: LeftOut['kind'], fault: (row: unknown) => string | null, out: LeftOut[]): T[] {
  const idOf = (row: unknown): string | null => (isObject(row) ? text(row.id) : null);
  const times = new Map<string, number>();
  for (const row of rows) {
    const id = idOf(row);
    if (id !== null) times.set(id, (times.get(id) ?? 0) + 1);
  }
  const said = new Set<string>();
  return rows.filter((row, i) => {
    const id = idOf(row), wrong = fault(row);
    if (wrong !== null) {
      out.push({ kind, id, detail: id === null ? `row ${i + 1}: ${wrong}` : wrong });
      return false;
    }
    const n = id === null ? 0 : (times.get(id) ?? 0);
    if (id === null || n < 2) return true;
    // Two rows with one id: nobody can say which one is right, so neither is shown.
    if (!said.has(id)) {
      said.add(id);
      out.push({ kind, id, detail: `the id stands ${n} times on the board, so none of these rows is shown` });
    }
    return false;
  }) as T[];
}

/** A board older than this many hours gives no state: each state is Unknown, with the last known state beside it. */
export const BOARD_OLD_HOURS = 24;

export interface ReadOptions {
  /** ISO time of the read, from the program that sends the board. The browser's clock is never used. Without it and without `age` nobody judged the age, and every state is Unknown. */
  now?: string;
  /**
   * The verdict of the caller about the age: whether the board is current, and the time that its age counts from.
   * With it the reader calculates no age of its own, and `now` is not used. A page then has one rule for the age, the one of its caller.
   */
  age?: AgeVerdict;
  /** The name of the project that this board belongs to. Each task view carries it, so that two boards can both hold a TSK-102. */
  project?: string;
}

const READ = new WeakMap<object, { now: string | null; age: AgeVerdict | null; project: string | null; leftOut: readonly LeftOut[] }>();

/** The key of a task among the tasks of all projects: "project/TSK-102", or the id alone for a board that was read without a project. */
export const taskKey = (task: { id: string; project?: string | null }): string => (task.project ? `${task.project}/${task.id}` : task.id);

/**
 * The age of a board at the time of its read. `asOf` is the time the age counts from.
 * With a verdict of the caller, `old` is that verdict and `hours` is `null`: nothing is calculated.
 * Without one, `hours` counts from `repository.as_of` to `now`.
 * `judged` is `false` when `readBoard` got neither: nobody judged the age, and such a board counts as old.
 */
export function boardAge(board: Board): { hours: number | null; old: boolean; asOf: string; judged: boolean } {
  const read = READ.get(board), asOf = board.repository.as_of;
  if (read?.age) return { hours: null, old: !read.age.current, asOf: read.age.asOf, judged: true };
  const now = read?.now ?? null;
  if (now === null) return { hours: null, old: true, asOf, judged: false };
  const passed = Date.parse(now) - Date.parse(asOf), hours = passed / 3_600_000;
  // A time that cannot be read counts as old. So does a board that is stamped after the time of the read: `hours` is then below zero.
  return Number.isFinite(hours) ? { hours, old: hours > BOARD_OLD_HOURS || passed < -CLOCK_DIFFERENCE_MINUTES * 60_000, asOf, judged: true } : { hours: null, old: true, asOf, judged: true };
}

/** Two clocks can differ by this many minutes. A board that is stamped later than that after the time of the read backs no state. */
export const CLOCK_DIFFERENCE_MINUTES = 2;

/**
 * Accepts a parsed JSON value. Refuses anything that is not a board/v1 document with a full stamp.
 * A row with a fault, and every row whose id stands twice, is left out and named in `boardLeftOut`. The rest of the board is read.
 * The value itself is not changed: the board that comes back is a copy with the rows that stay.
 */
export function readBoard(json: unknown, options: ReadOptions = {}): Board {
  if (!isObject(json)) throw new BoardError('not a board document: the value is no object');
  if (json.schema !== 'board/v1') throw new BoardError(`not a board/v1 document: schema is ${JSON.stringify(json.schema)}`);
  const stamp = json.repository;
  if (!isObject(stamp)) throw new BoardError('board/v1: the repository stamp is missing');
  for (const field of STAMP_FIELDS) {
    if (!(field in stamp)) throw new BoardError(`board/v1: the stamp field ${field} is missing`);
  }
  if (typeof stamp.as_of !== 'string') throw new BoardError('board/v1: the stamp field as_of is no text');
  if (!isFact(stamp.people, isObject)) throw new BoardError('board/v1: the stamp field people has another form');
  const epicRows = json.epics, taskRows = json.tasks, goalFact = json.goal;
  if (!Array.isArray(epicRows)) throw new BoardError('board/v1: epics is no list');
  if (!Array.isArray(taskRows)) throw new BoardError('board/v1: tasks is no list');
  if (!Array.isArray(json.sources)) throw new BoardError('board/v1: sources is no list');
  if (!isObject(goalFact)) throw new BoardError('board/v1: goal is missing');
  if (options.now !== undefined && !isTime(options.now)) throw new BoardError(`the time of the read is no ISO time: ${JSON.stringify(options.now)}`);
  const age = options.age;
  if (age !== undefined && !isVerdict(age)) throw new BoardError('the verdict about the age needs current (true or false) and asOf (an ISO time)');

  const leftOut: LeftOut[] = [];
  const epics = sift<BoardEpic>(epicRows, 'epic', epicFault, leftOut);
  const tasks = sift<BoardTask>(taskRows, 'task', taskFault, leftOut);
  const noGoal = (detail: string): Fact<BoardGoal> => ({ value: null, source: null, visibility: null, missing: { key: 'goal_other_form', detail } });
  let goal: Fact<BoardGoal>;
  const value = goalFact.value, goalValue = isObject(value) ? value : null;
  const conditionRows: unknown = goalValue?.finished_when, deliveryRows: unknown = goalValue?.deliveries;
  if (value === null || value === undefined) {
    goal = { ...(goalFact as unknown as Fact<BoardGoal>), value: null };
  } else if (goalValue === null || !Array.isArray(conditionRows) || !Array.isArray(deliveryRows) || !isObject(goalValue.next_delivery)) {
    const detail = 'finished_when, deliveries or next_delivery is missing or has another form';
    leftOut.push({ kind: 'goal', id: null, detail });
    goal = noGoal(`the goal on the board has another form: ${detail}`);
  } else {
    const finished_when = sift<BoardCondition>(conditionRows, 'condition', conditionFault, leftOut);
    const deliveries = sift<BoardDelivery>(deliveryRows, 'delivery', deliveryFault, leftOut);
    goal = { ...(goalFact as unknown as Fact<BoardGoal>), value: { ...(goalValue as unknown as BoardGoal), finished_when, deliveries } };
  }
  // The export names the records that it could not read. They stand in the same list.
  if (Array.isArray(json.damaged_records)) {
    for (const record of json.damaged_records as unknown[]) {
      if (isObject(record) && typeof record.path === 'string') leftOut.push({ kind: 'record', id: record.path, detail: text(record.error) ?? 'the export could not read the record' });
    }
  }
  const board = { ...json, epics, tasks, goal } as unknown as Board;
  READ.set(board, { now: options.now ?? null, age: age ? { current: age.current, asOf: age.asOf } : null, project: options.project || null, leftOut });
  return board;
}

/** The rows that `readBoard` left out of this board, each with what is wrong, and the records that the export could not read. Empty for a whole board. */
export const boardLeftOut = (board: Board): readonly LeftOut[] => READ.get(board)?.leftOut ?? [];

// ---------- sources

const made = new WeakSet<object>();

/** True for a state that came from this module, and so from a board. */
export const isReadState = (state: unknown): state is ShownState => typeof state === 'object' && state !== null && made.has(state);

const source = (kind: Source['kind'], from: string | null, at: string | null, missing: string | null = null, thisMachineOnly = false): Source => ({ kind, source: from, run: null, at, missing, thisMachineOnly });

const boardFrom = (board: Board): string => (board.repository.mode === 'online' ? 'Git and host' : 'Git');
/** What the document says of itself, before anybody judged its age. */
const documentSource = (board: Board): Source => source('verified', boardFrom(board), board.repository.as_of);

/**
 * Why this board backs no state now, or `null`. A board backs a state when Git was read for it and somebody judged its age as current:
 * the caller with a verdict, or this reader with the time of the read.
 */
function notBacked(board: Board): Reason | null {
  const git = (board.sources as unknown[]).find((s) => isObject(s) && s.id === 'git');
  if (!isObject(git) || git.read !== true) {
    const why = isObject(git) && isObject(git.missing) ? text(git.missing.detail) : null;
    return { key: 'source_not_read', detail: why ? `Git was not read: ${why}` : 'Git was not read' };
  }
  const age = boardAge(board);
  if (!age.judged) return { key: 'age_not_known', detail: 'the age of the board is not known' };
  if (age.old && age.hours !== null && age.hours < 0) return { key: 'board_in_future', detail: 'the time of the board lies in the future' };
  // With a verdict of the caller the limit is the caller's, so the sentence names no number of hours.
  if (age.old) return { key: 'board_old', detail: READ.get(board)?.age ? 'the board is not current' : `the board is older than ${BOARD_OLD_HOURS} hours` };
  return null;
}

/**
 * The source of the whole document: Git and the records, read at `repository.as_of`.
 * Unknown, with the reason, for a board that backs no state: Git was not read, nobody judged its age, or it is old.
 */
export function boardSource(board: Board): Source {
  const why = notBacked(board);
  return why ? source('unknown', boardFrom(board), boardAge(board).asOf, why.detail) : documentSource(board);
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
  // A value that names no source is not verified.
  if (from === null) return source('unknown', null, at, 'the board names no source for this value', local);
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

/** On a board that backs no state the state is Unknown, with the reason. What the board said stays beside it as the last known state, with the time of the board. */
function aged(state: ShownState, board: Board): ShownState {
  const why = notBacked(board);
  if (why === null) return state;
  const at = boardAge(board).asOf;
  return shown('unknown', [why], source('unknown', state.source.source, at, why.detail), { key: state.key, label: state.label, at });
}

function calculated(result: Calculated<string> | null, notProven: boolean, board: Board): ShownState {
  const ok = documentSource(board);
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

/** What the document lacks for "this task is on main", in words. `null`: the merge is in the document, with its commit and its source. */
function mergeMissing(task: BoardTask): string | null {
  const merge = task.facts.merge_on_main;
  if (task.on_main.value !== 'proven') return task.on_main.reasons[0]?.detail ?? `on_main says ${task.on_main.value}`;
  if (merge.value === null) return merge.missing?.detail ?? 'the board holds no merge on main';
  if (merge.value.commit === '') return 'the merge on main names no commit';
  if (!merge.source) return 'the merge on main names no source';
  return null;
}

/**
 * The state of a task before the age of the board is judged.
 * Done and Merged are drawn only with the merge on main in the same document. A state word `done` without it is Not proven, and the first reason names what is missing.
 * Merged: the merge is there and the record does not say `complete` yet. A record status that the board could not read leaves the state at Done.
 */
function taskStateOnBoard(task: BoardTask, board: Board): ShownState {
  const state = calculated(task.state, task.not_proven === true, board);
  if (state.key !== 'done') return state;
  const missing = mergeMissing(task);
  if (missing !== null) return shown('done-merge-not-recorded', [{ key: 'merge_not_in_data', detail: `the state says done: ${missing}` }, ...state.reasons], state.source);
  const record = task.record_status.value;
  if (record === null || record === 'complete') return state;
  return shown('merged', [...state.reasons, { key: 'record_open', detail: `the record says ${record}` }], state.source);
}

export const taskState = (task: BoardTask, board: Board): ShownState => aged(taskStateOnBoard(task, board), board);

const INDEX = new WeakMap<Board, { tasks: Map<string, BoardTask>; epics: Map<string, BoardEpic> }>();
function indexOf(board: Board): { tasks: Map<string, BoardTask>; epics: Map<string, BoardEpic> } {
  let index = INDEX.get(board);
  if (!index) {
    index = { tasks: new Map(board.tasks.map((t) => [t.id, t])), epics: new Map(board.epics.map((e) => [e.id, e])) };
    INDEX.set(board, index);
  }
  return index;
}

/** One sentence for each task behind an id that is not on main in this document. Empty: all of it is on main. A cancelled task does not count. */
function notOnMain(id: string, board: Board, seen: Set<string>): string[] {
  if (seen.has(id)) return [];
  seen.add(id);
  const { tasks, epics } = indexOf(board), task = tasks.get(id), epic = epics.get(id);
  if (task) {
    const state = taskStateOnBoard(task, board);
    return isOnMain(state.key) || state.key === 'cancelled' ? [] : [`${id} is ${state.label}`];
  }
  if (epic) return epic.tasks.length === 0 ? [`${id} names no task`] : epic.tasks.flatMap((t) => (tasks.has(t) ? notOnMain(t, board, seen) : [`${t} is not on the board`]));
  return [`${id} is not on the board`];
}

/** Done for an epic, a delivery or a condition is drawn only when every task that its ids name is on main in the same document. Else it is Not proven, with what is missing. */
function proved(state: ShownState, ids: readonly string[], board: Board): ShownState {
  if (state.key !== 'done') return state;
  const seen = new Set<string>();
  const missing = ids.length === 0 ? ['the board names nothing that proves it'] : ids.flatMap((id) => notOnMain(id, board, seen));
  if (missing.length === 0) return state;
  return shown('done-merge-not-recorded', [...missing.map((detail) => ({ key: 'proof_not_on_main', detail })), ...state.reasons], state.source);
}

const epicStateOnBoard = (epic: BoardEpic, board: Board): ShownState => proved(calculated(epic.state, false, board), epic.tasks.length === 0 ? [] : epic.tasks, board);
export const epicState = (epic: BoardEpic, board: Board): ShownState => aged(epicStateOnBoard(epic, board), board);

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
  const from = factSource(epic.target_date, board);
  // A date without a source is not shown as a date.
  return { date: from.kind === 'verified' ? epic.target_date.value : null, kind: 'due', firstDate: null, moves: [], source: from };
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
      mergedAt: mergeMissing(t) === null ? (t.facts.merge_on_main.value?.time ?? null) : null,
    }))
    .sort((a, b) => a.id.localeCompare(b.id, 'en', { numeric: true }));
}

/** The deliveries of the goal, in the order of the record. Empty when the board has no goal. */
export function deliveryViews(board: Board): DeliveryView[] {
  const goal = board.goal.value;
  if (!goal) return [];
  const next = goal.next_delivery.value;
  return goal.deliveries.map((d) => {
    const onBoard = proved(calculated(d.state, false, board), [...d.scope, ...d.proven_by.map((p) => p.proof)], board);
    return {
      id: d.id,
      outcome: d.outcome,
      priority: priorityOf(d.priority, null),
      due: dueOfDelivery(d.due, board),
      state: aged(onBoard, board),
      scope: d.scope,
      stillMissing: stillMissing(onBoard.reasons),
      next: d.id === next,
    };
  });
}

const MISSING_KEYS = new Set(['proof_not_done', 'proof_unknown', 'proof_not_on_main']);
const stillMissing = (reasons: readonly Reason[]): string[] => [...new Set(reasons.filter((r) => MISSING_KEYS.has(r.key)).map((r) => r.detail))];

/** The conditions of the goal (`finished_when`), in the order of the record. Empty when the board has no goal. */
export function conditionViews(board: Board): ConditionView[] {
  const goal = board.goal.value;
  if (!goal) return [];
  return goal.finished_when.map((c) => {
    const onBoard = proved(calculated(c.state, false, board), c.proven_by.map((p) => p.proof), board);
    return {
      id: c.id,
      text: c.text,
      state: aged(onBoard, board),
      provenBy: c.proven_by.map((p) => ({ proof: p.proof, state: aged(proved(calculated(p.state, false, board), [p.proof], board), board) })),
      stillMissing: stillMissing(onBoard.reasons),
    };
  });
}

// ---------- a document of Agent Fleet

/** A state object as the Rust program writes it: kind, value, name, basis, reasons, reported and source. */
const isFleetState = (v: Record<string, unknown>): boolean =>
  typeof v.kind === 'string' && typeof v.basis === 'string' && typeof v.name === 'string' && 'value' in v && Array.isArray(v.reasons) && isObject(v.source);

function fleetState(s: Record<string, unknown>, verdict: AgeVerdict | null): ShownState {
  const ref = s.source as Record<string, unknown>, from = text(ref.id), at = text(ref.as_of), last = text(ref.last_good);
  const problem = isObject(ref.problem) ? (text(ref.problem.detail) ?? text(ref.problem.code) ?? 'the source has a problem') : null;
  const reasons: Reason[] = (s.reasons as unknown[]).filter(isObject).map((r) => ({ key: String(r.key), detail: String(r.detail) }));
  const unknown = (key: string, detail: string): ShownState => shown('unknown', [{ key, detail }, ...reasons], source('unknown', from, last ?? at, detail));
  // A source with a problem never backs a state, whatever the object says beside it.
  // `last_known` holds value, name and at. The value decides which state it was, by the same map as a state; the name of the document is not used.
  // It is shown only when this version knows the value and the time is given.
  const then = isObject(s.last_known) ? s.last_known : {}, thenAt = text(then.at);
  const thenKey = own(own(FROM_FLEET, String(s.kind)), text(then.value) ?? '') as StateKey | undefined;
  // What somebody wrote stays Reported as the last known state too.
  const wasKey: StateKey | undefined = thenKey !== undefined && (s.basis === 'reported' || isObject(s.reported)) ? 'reported' : thenKey;
  const lastKnown = wasKey !== undefined && Object.hasOwn(STATES, wasKey) && thenAt !== null ? { key: wasKey, label: STATES[wasKey].label, at: thenAt } : null;
  if (problem !== null) return shown('unknown', reasons.length > 0 ? reasons : [{ key: 'source_problem', detail: problem }], source('unknown', from, last ?? at, problem), lastKnown);
  if (s.basis === 'unknown') return shown('unknown', reasons, source('unknown', from, last ?? at, reasons[0]?.detail ?? 'the document gives no reason'), lastKnown);
  const kind = s.kind as string, value = text(s.value);
  if (value === null) return unknown('no_value', 'the document gives no value');
  const key = own(own(FROM_FLEET, kind), value) as StateKey | undefined;
  if (key === undefined || !Object.hasOwn(STATES, key)) return unknown('value_not_known', `value not known to this version: ${kind} ${value}`);
  const detail = own(own(FROM_FLEET.detail as unknown as Record<string, Record<string, string>>, kind), value);
  const all = detail ? [{ key: 'stored_value', detail }, ...reasons] : reasons;
  if (s.basis === 'reported') {
    // What somebody wrote is never a state such as Done, whatever value was stored. It is Reported, the stored value stands beside it as a reason,
    // and the source carries who wrote it, the run and the time. Reported is not counted as work.
    const who = isObject(s.reported) ? s.reported : {}, said = detail ?? STATES[key].label.toLowerCase();
    return shown('reported', [{ key: 'stored_value', detail: said }, ...reasons], { kind: 'reported', source: from, by: text(who.by), run: text(who.run), at: text(who.at), missing: null, thisMachineOnly: false });
  }
  if (s.basis !== 'verified') return unknown('basis_not_known', `basis not known to this version: ${String(s.basis)}`);
  // Verified needs a source with a name and a time of its read.
  if (from === null) return unknown('no_source', 'the document names no source for this state');
  if (!isTime(at)) return unknown('no_source_time', 'the source has no time of its read');
  if (key === 'unknown') return shown('unknown', all, source('unknown', from, at, all[0]?.detail ?? 'the document gives no reason'));
  // And it needs the verdict of the caller that the document is current. Without one, or with "not current", what the document said is the last known state.
  if (verdict === null || !verdict.current) {
    const why: Reason = verdict === null ? { key: 'age_not_known', detail: 'the age of the document is not known' } : { key: 'document_old', detail: 'the document is not current' };
    const then = verdict?.asOf ?? at;
    return shown('unknown', [why], source('unknown', from, then, why.detail), { key, label: STATES[key].label, at: then });
  }
  return shown(key, all, source('verified', from, at));
}

/** What `readFleetStates` takes beside the document. */
export interface FleetOptions {
  /**
   * The verdict of the caller about the age of the document: whether it is current, and the time that its age counts from.
   * Without it nobody judged the age, and every verified state is Unknown with the reason. This reader has no limit of its own for such a document.
   */
  age?: AgeVerdict;
}

/**
 * Reads the states of one document of Agent Fleet. The Rust program calculated them; this function only gives each one its words.
 * It refuses a document of another schema. `of` knows the state objects of this document only: a copy or a typed object gives Unknown.
 */
export function readFleetStates(json: unknown, options: FleetOptions = {}): FleetStates {
  if (!isObject(json)) throw new BoardError('not a document of Agent Fleet: the value is no object');
  if (json.schema !== FLEET_SCHEMA) throw new BoardError(`not a ${FLEET_SCHEMA} document: schema is ${JSON.stringify(json.schema)}`);
  const age = options.age;
  if (age !== undefined && !isVerdict(age)) throw new BoardError('the verdict about the age needs current (true or false) and asOf (an ISO time)');
  const verdict: AgeVerdict | null = age ? { current: age.current, asOf: age.asOf } : null;
  const states = new WeakMap<object, ShownState>();
  let count = 0;
  const walk = (v: unknown): void => {
    if (Array.isArray(v)) { v.forEach(walk); return; }
    if (!isObject(v)) return;
    if (isFleetState(v)) { states.set(v, fleetState(v, verdict)); count += 1; return; }
    Object.values(v).forEach(walk);
  };
  walk(json);
  return {
    schema: FLEET_SCHEMA,
    age: verdict,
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
