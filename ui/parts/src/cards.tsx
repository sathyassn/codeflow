// Delivery card and project row: what Home and the goal show.
import { STATE_ORDER, STATES } from '../../board/index.js';
import type { DeliveryView, Source, StateCounts } from '../../board/index.js';
import { cx, Priority, safeState, SourceMark, StateSign, type PartProps } from './marks.js';
import { DueDate } from './surfaces.js';

interface OpenTitleProps {
  label: string;
  href?: string;
  onOpen?: () => void;
}

/** A title that opens something: a link with `href`, a button with `onOpen`, else plain text. */
export function OpenTitle({ label, href, onOpen }: OpenTitleProps) {
  if (href) return <a className="cfc-open" href={href}>{label}</a>;
  if (onOpen) return <button type="button" className="cfc-open" onClick={onOpen}>{label}</button>;
  return <>{label}</>;
}

export interface DeliveryCardProps extends PartProps {
  delivery: DeliveryView;
  /** ISO time the days are counted from: `repository.as_of` of the board. */
  asOf: string;
  /** How many tasks of the delivery are done, as the data gives it. The card shows the numbers and counts nothing itself. */
  tasks?: { done: number; of: number };
  /** Makes the outcome a link. */
  href?: string;
  /** Makes the outcome a button. */
  onOpen?: (id: string) => void;
}

export function DeliveryCard({ delivery, asOf, tasks, href, onOpen, className, id }: DeliveryCardProps) {
  const state = safeState(delivery.state), done = state.key === 'done';
  return (
    <article id={id} className={cx('cfc-card', 'cfc-delivery', className)} data-next={delivery.next ? '' : undefined} data-key={state.key} aria-label={`Delivery ${delivery.id}`}>
      <div className="cfc-card-h">
        <h3><OpenTitle label={delivery.outcome} href={href} onOpen={onOpen ? () => onOpen(delivery.id) : undefined} /></h3>
        {delivery.next ? <span className="cfc-chip" data-line="">Next delivery</span> : null}
      </div>
      <div className="cfc-row" data-gap="s">
        <span className="cfc-mono cfc-quiet">{delivery.id}</span>
        <StateSign state={state} />
        <Priority value={delivery.priority} />
        <DueDate due={delivery.due} asOf={asOf} done={done} showHistory />
        {tasks ? <span className="cfc-num">{`${tasks.done} of ${tasks.of} tasks done`}</span> : null}
      </div>
      {!done ? (
        <div className="cfc-delivery-m">
          <b className="cfc-label">Still missing</b>
          {delivery.stillMissing.length > 0 ? (
            <ul className="cfc-list">{delivery.stillMissing.map((line) => <li className="cfc-item" key={line}>{line}</li>)}</ul>
          ) : (
            <p className="cfc-quiet">Not recorded</p>
          )}
        </div>
      ) : null}
      <SourceMark source={state.source} />
    </article>
  );
}

export interface ProjectRowProps extends PartProps {
  /** Name of the repository or project. */
  name: string;
  /** From `countStates`. It draws the bar. */
  counts: StateCounts;
  /**
   * The numbers that came with the data, such as `counts.done` and `counts.tasks` of the board. The row then shows these and does not count again.
   * Without them it counts Done and Merged among the states that count as work.
   */
  done?: number;
  total?: number;
  /** The next delivery, or `null` when the board has no goal or all deliveries are done. */
  next?: DeliveryView | null;
  /** Where the board was read, with its time: from `boardSource`. */
  source: Source;
  asOf: string;
  href?: string;
  onOpen?: (name: string) => void;
}

/** One repository in a list of repositories: its tasks by state, its next delivery, and the age of its data. */
export function ProjectRow({ name, counts, done, total, next = null, source, asOf, href, onOpen, className, id }: ProjectRowProps) {
  const counted = STATE_ORDER.filter((k) => STATES[k].counted), aside = STATE_ORDER.filter((k) => !STATES[k].counted && counts[k] > 0);
  const all = counted.reduce((sum, k) => sum + counts[k], 0);
  const bar = counted.filter((k) => counts[k] > 0);
  const words = bar.map((k) => `${counts[k]} ${STATES[k].label}`).join(', ');
  return (
    <div id={id} className={cx('cfc-item', 'cfc-project', className)}>
      <span className="cfc-grow">
        <b><OpenTitle label={name} href={href} onOpen={onOpen ? () => onOpen(name) : undefined} /></b>
        <small>
          {next ? <>Next delivery: {next.outcome} <DueDate due={next.due} asOf={asOf} /></> : 'No next delivery'}
        </small>
      </span>
      {all > 0 ? (
        <span className="cfc-stackbar" role="img" aria-label={`${name}: ${words}`}>
          {bar.map((k) => <i key={k} data-k={STATES[k].mark} style={{ ['--v' as string]: counts[k] }} title={`${counts[k]} ${STATES[k].label}`} />)}
        </span>
      ) : (
        <span className="cfc-quiet">No tasks</span>
      )}
      <span className="cfc-num">{`${done ?? counts.done + counts.merged} of ${total ?? all} done`}</span>
      {aside.length > 0 ? <span className="cfc-quiet">{aside.map((k) => `${counts[k]} ${STATES[k].label}`).join(', ')}</span> : null}
      <SourceMark source={source} short />
    </div>
  );
}
