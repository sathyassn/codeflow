// The small marks: state, source of a statement, priority, place in the queue.
import { isReadState, PRIORITIES, SOURCES, STATES, unreadState } from '../../board/index.js';
import type { PriorityValue, ShownState, Source } from '../../board/index.js';
import { timeWord } from './dates.js';

export const cx = (...names: (string | false | null | undefined)[]): string | undefined => names.filter(Boolean).join(' ') || undefined;

export interface PartProps {
  className?: string;
  id?: string;
}

/** A state that no board gave is drawn as Unknown. */
export const safeState = (state: ShownState): ShownState => (isReadState(state) ? state : unreadState());

export interface StateSignProps extends PartProps {
  state: ShownState;
  /** `sign`: mark and word. `chip`: the same on a filled ground. `mark`: the word only for a screen reader. */
  form?: 'sign' | 'chip' | 'mark';
  /** Shows the detail of the first reason after the word. */
  showReason?: boolean;
}

export function StateSign({ state, form = 'sign', showReason = false, className, id }: StateSignProps) {
  const s = safeState(state), mark = STATES[s.key].mark, reason = showReason ? s.reasons[0]?.detail : undefined;
  if (form === 'mark') return <i id={id} className={cx('cfc-mark', className)} data-state={mark} data-key={s.key} role="img" aria-label={s.label} title={`${s.label}: ${s.help}`} />;
  return (
    <span id={id} className={cx(form === 'chip' ? 'cfc-chip' : 'cfc-st', className)} data-state={form === 'chip' ? mark : undefined} data-key={s.key} title={s.help}>
      <i className="cfc-mark" data-state={mark} aria-hidden="true" />
      {s.label}
      {reason ? <small className="cfc-quiet">{reason}</small> : null}
    </span>
  );
}

/** The words after the mark: the source and its time, or the run and its time. */
export function sourceWords(source: Source): string {
  const at = source.at ? timeWord(source.at) : null;
  if (source.kind === 'reported') return [source.run, at].filter(Boolean).join(', ');
  if (source.kind === 'unknown') return [source.source, at ? `last read ${at}` : null].filter(Boolean).join(', ');
  return [source.source, at].filter(Boolean).join(', ');
}

export interface SourceMarkProps extends PartProps {
  source: Source;
  /** Mark and word only. The source and the time move to the tooltip. */
  short?: boolean;
}

export function SourceMark({ source, short = false, className, id }: SourceMarkProps) {
  const words = sourceWords(source), label = SOURCES[source.kind].label;
  const tip = [words, source.missing, source.thisMachineOnly ? 'seen on the machine that wrote the export only' : null].filter(Boolean).join('. ');
  return (
    <span id={id} className={cx('cfc-basis', className)} data-basis={source.kind} title={tip || SOURCES[source.kind].help}>
      {source.kind === 'unknown' ? <i className="cfc-mark" data-state="unknown" aria-hidden="true" /> : <i className="cfc-mark" data-basis={source.kind} aria-hidden="true" />}
      <b>{label}</b>
      {!short && words ? <> {source.at ? <time dateTime={source.at}>{words}</time> : words}</> : null}
      {short && tip ? <span className="cfc-vh">{tip}</span> : null}
    </span>
  );
}

export interface ReportedNoteProps extends PartProps {
  /** What the agent wrote, unchanged. */
  text: string;
  /** The run that wrote it. */
  run: string;
  /** ISO time of the note. */
  at: string;
}

/** Text that an agent wrote. It is never a state: it stands under the word Reported, with its run and time. */
export function ReportedNote({ text, run, at, className, id }: ReportedNoteProps) {
  return (
    <div id={id} className={cx('cfc-reported', className)}>
      <p>{text}</p>
      <SourceMark source={{ kind: 'reported', source: null, run, at, missing: null, thisMachineOnly: false }} />
    </div>
  );
}

export interface PriorityProps extends PartProps {
  value: PriorityValue;
  /** The sign alone. The word stays for a screen reader. */
  short?: boolean;
}

export function Priority({ value, short = false, className, id }: PriorityProps) {
  const known = value in PRIORITIES ? value : 'unknown', label = PRIORITIES[known].label;
  return (
    <span id={id} className={cx('cfc-pri', className)} data-v={known} title={`Priority: ${label}`}>
      {short ? <span className="cfc-vh">{`Priority: ${label}`}</span> : label}
    </span>
  );
}

export interface QueuePlaceProps extends PartProps {
  /** 1 is the first place. `null`: not in the queue. */
  place: number | null;
}

export function QueuePlace({ place, className, id }: QueuePlaceProps) {
  if (place === null || !Number.isInteger(place) || place < 1) return <span id={id} className={cx('cfc-place', className)} data-none="">Not in the queue</span>;
  return <span id={id} className={cx('cfc-place', className)} title={`Place in the queue: ${place}`}>{`#${place}`}</span>;
}
