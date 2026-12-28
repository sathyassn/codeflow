// The board/v1 document, as `codeflow board export` writes it (docs/architecture/work-boards.md).
// Only the fields that the parts read are typed closely. The reader keeps every other field as it is.

export interface Reason {
  key: string;
  detail: string;
}

/** A value read from a source. */
export interface Fact<T> {
  value: T | null;
  source: string | null;
  visibility: 'repository' | 'host' | 'this_machine' | null;
  missing: Reason | null;
}

/** A value that the export calculated. */
export interface Calculated<T> {
  value: T;
  reasons: Reason[];
}

export type BoardStateValue =
  | 'done'
  | 'in_progress'
  | 'needs_review'
  | 'ready_to_merge'
  | 'on_hold'
  | 'to_do'
  | 'unknown';

export interface BoardRepository {
  commit: string;
  branch: string | null;
  commit_time: string;
  as_of: string;
  uncommitted_changes: boolean;
  main: Fact<{ ref: string; commit: string; fetched_at: string }>;
  shallow: boolean;
  codeflow_version: string;
  codeflow_source: string;
  mode: 'offline' | 'online';
  host: { host: string; repository: string; read_at: string } | null;
  people: Fact<{ names_allowed: boolean; visibility: 'public' | 'private' }>;
}

export interface BoardSource {
  id: string;
  read: boolean;
  visibility: string | null;
  missing: Reason | null;
}

export interface BoardDueMove {
  to: string;
  reason: string;
}

export interface BoardDue {
  first: string;
  current: string;
  moves: BoardDueMove[];
}

export interface BoardProof {
  proof: string;
  state: Calculated<string>;
}

export interface BoardCondition {
  id: string;
  text: string;
  proven_by: BoardProof[];
  state: Calculated<string>;
}

export interface BoardDelivery {
  id: string;
  outcome: string;
  priority: string;
  due: BoardDue | null;
  scope: string[];
  proven_by: BoardProof[];
  state: Calculated<string>;
}

export interface BoardGoal {
  statement: string;
  approval: Fact<Record<string, unknown>>;
  proposal: string | null;
  finished_when: BoardCondition[];
  deliveries: BoardDelivery[];
  next_delivery: Calculated<string | null>;
}

export interface BoardEpic {
  id: string;
  title: string;
  tasks: string[];
  record_status: Fact<string>;
  blockers: Fact<string[]>;
  people: Fact<string[]>;
  priority: Fact<string>;
  target_date: Fact<string>;
  state: Calculated<string> | null;
}

export interface BoardTask {
  id: string;
  title: string;
  epic: string | null;
  record_status: Fact<string>;
  readiness: Calculated<string | null>;
  blockers: Fact<string[]>;
  depends_on: string[];
  people: Fact<string[]>;
  priority: Fact<string>;
  facts: {
    branch_head: Fact<{ ref: string; commit: string }>;
    merge_on_main: Fact<{ commit: string; time: string; found_by: string; pr: number | null; witness?: string | null }>;
    approved_commit: Fact<{ commit: string; by: string }>;
    last_full_test: Fact<{ commit: string; kind: string; result: string; run: string | null }>;
  };
  on_main: Calculated<string>;
  ready_to_merge: Calculated<string>;
  not_proven: boolean;
  state: Calculated<string> | null;
}

export interface Board {
  schema: 'board/v1';
  repository: BoardRepository;
  sources: BoardSource[];
  goal: Fact<BoardGoal>;
  epics: BoardEpic[];
  tasks: BoardTask[];
  damaged_records: { path: string; error: string }[];
  counts: { tasks: number; done: number; not_proven: number; unknown: number };
  digest: string;
}

// ---------- what the parts take

export type StateKey =
  | 'to-do'
  | 'in-progress'
  | 'on-hold'
  | 'needs-review'
  | 'ready-to-merge'
  | 'done'
  | 'merged'
  | 'done-merge-not-recorded'
  | 'cancelled'
  | 'unknown'
  | 'received'
  | 'reported'
  | 'saved'
  | 'applied'
  | 'expired'
  | 'deprecated';

export type SourceKind = 'verified' | 'reported' | 'unknown';

/**
 * Where a statement comes from. A state of a board is verified or unknown, never reported.
 * A document of Agent Fleet can mark a stored value as reported, with who wrote it and when. Such a value has the state key `reported` and no other.
 */
export interface Source {
  kind: SourceKind;
  /** Such as "Git", for verified and unknown. */
  source: string | null;
  /** The teammate or the person who wrote it, for reported. */
  by?: string | null;
  /** The run that wrote the text, for reported. */
  run: string | null;
  /** ISO time of the read, or of the note. */
  at: string | null;
  /** Why the value is missing, for unknown. */
  missing: string | null;
  /** The fact can be seen on the machine that wrote the export only. */
  thisMachineOnly: boolean;
}

/** A row that the reader left out of a board, or a record that the export could not read. */
export interface LeftOut {
  kind: 'task' | 'epic' | 'delivery' | 'condition' | 'goal' | 'record';
  /** The id of the row, or the path of the record. `null` when the row has none. */
  id: string | null;
  /** What is wrong with it. */
  detail: string;
}

/** The verdict of the caller about the age of a document: whether it is current, and the time that its age counts from. */
export interface AgeVerdict {
  current: boolean;
  asOf: string;
}

/** One condition of the goal, from `finished_when`. */
export interface ConditionView {
  id: string;
  text: string;
  state: ShownState;
  /** Each proof with its own state, in the order of the record. */
  provenBy: { proof: string; state: ShownState }[];
  stillMissing: string[];
}

/** The states of one document of Agent Fleet, from `readFleetStates`. */
export interface FleetStates {
  schema: string;
  /** The verdict of the caller about the age of the document, or `null` when the caller gave none. */
  age: AgeVerdict | null;
  /** `evaluated_at` of the document. */
  evaluatedAt: string | null;
  /** How many state objects the document holds. */
  count: number;
  /** The state for one state object of this document. Any other value gives Unknown. */
  of(state: unknown): ShownState;
}

/** A state as a part draws it. Only the functions of `cf-ui/board` make one, from a board or from a document of Agent Fleet. */
export interface ShownState {
  readonly key: StateKey;
  readonly label: string;
  readonly help: string;
  readonly reasons: readonly Reason[];
  readonly source: Source;
  /** Set for an old source only: what the board said with the time of the board, or `last_known` of a state in a document of Agent Fleet. The state itself is then Unknown. */
  readonly lastKnown: { readonly key: StateKey; readonly label: string; readonly at: string } | null;
}

export type PriorityValue = 'critical' | 'high' | 'normal' | 'low' | 'none' | 'unknown';

export interface DueView {
  /** The date in force, ISO day. */
  date: string | null;
  /** Only a due date can be overdue. */
  kind: 'due' | 'estimate';
  firstDate: string | null;
  /** Oldest first. */
  moves: BoardDueMove[];
  source: Source;
}

export interface TaskView {
  id: string;
  /** The project of its board, from the options of `readBoard`. `null` when the board was read without one. */
  project: string | null;
  /** `repository.as_of` of its board: the time its days are counted from. */
  asOf: string;
  title: string;
  epic: string | null;
  state: ShownState;
  priority: PriorityValue;
  /** `null`: the repository shows no names. */
  people: string[] | null;
  /** The target date of its epic. */
  due: DueView | null;
  /** Ids in `depends_on` that are not done. */
  waitingFor: string[];
  blockers: string[];
  mergedAt: string | null;
}

export interface DeliveryView {
  id: string;
  outcome: string;
  priority: PriorityValue;
  due: DueView | null;
  state: ShownState;
  scope: string[];
  stillMissing: string[];
  next: boolean;
}

export type StateCounts = Record<StateKey, number>;
