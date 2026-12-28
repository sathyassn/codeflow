// Delivery card and project row: what Home and the goal show.
import { STATE_ORDER, STATES } from '../../board/index.js';
import type { DeliveryView, Source, StateCounts, StateKey } from '../../board/index.js';
import { programAddress } from './address.js';
import { timeWord } from './dates.js';
import { cx, Priority, safeState, SourceMark, StateSign, type PartProps } from './marks.js';
import { DueDate } from './surfaces.js';

interface OpenTitleProps {
  label: string;
  href?: string;
  onOpen?: () => void;
}

/**
 * An address from a record is a link only when it leads to an allowed place: an `https:` address, or a place of the program itself
 * (a path that starts with one `/`, with `./` or `../`, a `#` mark or a `?` query). Every other address gives `null`:
 * `javascript:`, `data:`, `http:`, an address with another scheme, `//host`, a backslash or a control character.
 *
 * A place of the program is resolved here against the address of the program (`programAddress`), never against the base address of the page,
 * and it is allowed only when the result has the same origin. What comes back is that full, checked address, and the link is drawn with it.
 * So a `<base>` element in the page cannot send the click elsewhere. Where the address of the program is not known, such a place gives `null`.
 */
export function allowedHref(href: string | null | undefined, program: string | null = programAddress()): string | null {
  if (typeof href !== 'string') return null;
  const address = href.trim();
  // A browser drops tab and line break inside an address and reads a backslash as a slash, so "java\tscript:" and "/\host" are refused as a whole.
  if (address === '' || /[\u0000-\u001f\u007f\\]/.test(address)) return null;
  if (/^https:\/\/[^/?#\s]/i.test(address)) return address;
  if (!/^(\/(?!\/)|\.\.?\/|#|\?)/.test(address) || program === null) return null;
  try {
    const home = new URL(program), to = new URL(address, home);
    if (to.origin !== home.origin || to.origin === 'null' || (to.protocol !== 'https:' && to.protocol !== 'http:')) return null;
    return to.href;
  } catch {
    return null;
  }
}

/** A title that opens something: a link with an allowed `href`, a button with `onOpen`, else plain text. */
export function OpenTitle({ label, href, onOpen }: OpenTitleProps) {
  const to = allowedHref(href);
  if (to !== null) return <a className="cfc-open" href={to}>{label}</a>;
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
   * The numbers that came with the data, such as `counts.done` and `counts.tasks` of the board.
   * The row always counts the checked rows itself: Done and Merged among all tasks that are not cancelled. A task that is Unknown or Not proven is a task: it is counted and named.
   * When the numbers of the data say something else, the row shows what it counted and adds "last known: the document says ...". Done is never higher than the rows prove.
   * When the source is not verified, the numbers of the data are old. They are shown as last known, with the time of the source.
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
  const n = (k: StateKey): number => counts[k] ?? 0;
  // The bar holds every task that is not cancelled. Not proven and Unknown have no colour of their own and take the neutral one.
  const inBar = (k: StateKey): boolean => STATES[k].counted || k === 'unknown' || k === 'done-merge-not-recorded';
  const bar = STATE_ORDER.filter((k) => inBar(k) && n(k) > 0), aside = STATE_ORDER.filter((k) => !STATES[k].counted && n(k) > 0);
  const all = bar.reduce((sum, k) => sum + n(k), 0), any = STATE_ORDER.some((k) => n(k) > 0);
  const words = bar.map((k) => `${n(k)} ${STATES[k].label}`).join(', ');
  const current = source.kind === 'verified', given = done !== undefined && total !== undefined;
  // Done is what the checked rows prove: Done and Merged. A number of the document never raises it.
  // The totals of the document agree when they name the same Done, and the same total with or without the cancelled tasks.
  const proven = n('done') + n('merged'), agrees = given && done === proven && (total === all || total === all + n('cancelled'));
  let numbers: string, differs: string | null = null;
  if (current) {
    numbers = `${proven} of ${agrees ? total : all} done`;
    if (given && !agrees) differs = `last known: the document says ${done} of ${total} done`;
  } else if (given) numbers = `last known: ${done} of ${total} done${source.at ? `, ${timeWord(source.at)}` : ''}`;
  else numbers = all === 1 ? '1 task' : `${all} tasks`;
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
          {bar.map((k) => <i key={k} data-k={STATES[k].counted ? STATES[k].mark : 'neutral'} style={{ ['--v' as string]: n(k) }} title={`${n(k)} ${STATES[k].label}`} />)}
        </span>
      ) : !any ? (
        <span className="cfc-quiet">No tasks</span>
      ) : null}
      {all > 0 || given ? <span className="cfc-num">{numbers}</span> : null}
      {differs ? <span className="cfc-quiet" data-differs="">{differs}</span> : null}
      {aside.length > 0 ? <span className="cfc-quiet">{aside.map((k) => `${n(k)} ${STATES[k].label}`).join(', ')}</span> : null}
      <SourceMark source={source} short />
    </div>
  );
}
