// Due date, and the three states of missing content: empty, old, unknown.
import type { DueView, LeftOut, Source } from '../../board/index.js';
import { dayWord, dueWords, historyWords, timeWord } from './dates.js';
import { cx, sourceWords, type PartProps } from './marks.js';

export interface DueDateProps extends PartProps {
  /** `null` shows "No due date". */
  due: DueView | null;
  /** ISO time the days are counted from: `repository.as_of` of the board. */
  asOf: string;
  /** A finished item is never overdue. */
  done?: boolean;
  /** Adds the first date and the number of moves when the date was moved. */
  showHistory?: boolean;
}

export function DueDate({ due, asOf, done = false, showHistory = false, className, id }: DueDateProps) {
  if (due !== null && due.date === null) {
    const why = due.source.missing ?? 'the date could not be read';
    return <span id={id} className={cx('cfc-date', className)} data-due="none" title={why}>Unknown<span className="cfc-vh">{`: ${why}`}</span></span>;
  }
  const words = dueWords(due?.date ?? null, asOf, due?.kind, done);
  const moves = due?.moves ?? [], history = showHistory && due ? historyWords(due.firstDate, moves.length, asOf) : '';
  const full = due?.date ? [`${due.kind === 'estimate' ? 'Estimate' : 'Due date'}: ${dayWord(due.date, asOf)}`, ...moves.map((m) => `moved to ${dayWord(m.to, asOf)}: ${m.reason}`)].join('. ') : undefined;
  const chip = (
    <span id={history ? undefined : id} className={cx('cfc-date', !history && className)} data-due={words.key} title={full}>
      {words.key === 'overdue' ? <i className="cfc-mark" data-state="overdue" aria-hidden="true" /> : null}
      {due?.date ? <time dateTime={due.date.slice(0, 10)}>{words.text}</time> : words.text}
    </span>
  );
  if (!history) return chip;
  return (
    <span id={id} className={cx('cfc-due', className)}>
      {chip}
      <small className="cfc-quiet">{history}</small>
    </span>
  );
}

export interface EmptyStateProps extends PartProps {
  /** What is empty. */
  title: string;
  /** Why, and the next step. */
  text?: string;
  actionLabel?: string;
  onAction?: () => void;
}

export function EmptyState({ title, text, actionLabel, onAction, className, id }: EmptyStateProps) {
  return (
    <div id={id} className={cx('cfc-empty', className)}>
      <b>{title}</b>
      {text ? <p>{text}</p> : null}
      {actionLabel && onAction ? <button type="button" className="cfc-btn" data-variant="primary" onClick={onAction}>{actionLabel}</button> : null}
    </div>
  );
}

export interface OldDataProps extends PartProps {
  /** The source that is too old, with its last time. */
  source: Source;
  /** The allowed age in words, such as "1 hour". */
  limit?: string;
  /** `notice`: a block above the content. `inline`: beside one number. */
  form?: 'notice' | 'inline';
}

/** The last values stay on the screen. This part says that they are old, from which source, and since when. */
export function OldData({ source, limit, form = 'notice', className, id }: OldDataProps) {
  const name = source.source ?? 'The source', at = source.at ? timeWord(source.at) : null;
  if (form === 'inline') {
    return (
      <span id={id} className={cx('cfc-fresh', className)} data-old="">
        <i className="cfc-mark" data-state="at-risk" aria-hidden="true" />
        {at ? `old, ${name} as of ${at}` : `old, ${name}`}
      </span>
    );
  }
  return (
    <div id={id} className={cx('cfc-notice', className)} role="status" data-old="">
      <i className="cfc-mark" data-state="at-risk" aria-hidden="true" />
      <div className="cfc-grow">
        <b>Old data</b>
        {at ? `${name} was last read ${at}.` : `${name} has no time of its last read.`}
        {limit ? ` The limit is ${limit}.` : ''}
      </div>
    </div>
  );
}

export interface LeftOutNoteProps extends PartProps {
  /** From `boardLeftOut`: the rows that the reader left out, and the records that the export could not read. */
  items: readonly LeftOut[];
}

const KIND_WORDS: Record<LeftOut['kind'], string> = { task: 'Task', epic: 'Epic', delivery: 'Delivery', condition: 'Condition', goal: 'Goal', record: 'Record' };

/** Names each row that is not on the page, with what is wrong with it. The rest of the board stays beside it. Nothing for a whole board. */
export function LeftOutNote({ items, className, id }: LeftOutNoteProps) {
  if (items.length === 0) return null;
  return (
    <div id={id} className={cx('cfc-notice', className)} role="status" data-left-out="">
      <i className="cfc-mark" data-state="at-risk" aria-hidden="true" />
      <div className="cfc-grow">
        <b>Left out of this board</b>
        <ul className="cfc-list cfc-left-out">
          {items.map((item, i) => <li className="cfc-item" key={`${item.kind}-${item.id ?? ''}-${i}`}>{`${KIND_WORDS[item.kind]}${item.id ? ` ${item.id}` : ''}: ${item.detail}`}</li>)}
        </ul>
      </div>
    </div>
  );
}

export interface UnknownValueProps extends PartProps {
  /** Why the value is missing. A screen reader reads it, and the tooltip shows it. */
  reason: string;
  /** The missing source and its last time. */
  source?: Source;
}

/** A value that could not be read. It names the source and its last time, never a guess. */
export function UnknownValue({ reason, source, className, id }: UnknownValueProps) {
  const words = source ? sourceWords({ ...source, kind: 'unknown' }) : '';
  return (
    <span id={id} className={cx('cfc-basis', className)} data-basis="unknown" title={reason}>
      <i className="cfc-mark" data-state="unknown" aria-hidden="true" />
      <b>Unknown</b>
      {words ? <> {words}</> : null}
      <span className="cfc-vh">{`. ${reason}`}</span>
    </span>
  );
}
