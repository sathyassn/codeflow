// Days and times in words. Days are counted from the time of the export, never from the clock of the browser.

const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
const DAY = /^(\d{4})-(\d{2})-(\d{2})/;
const TIME = /^\d{4}-\d{2}-\d{2}T(\d{2}):(\d{2})/;

/** Days since 1 January 1970 for the day written in an ISO text, or null when it has none. */
function dayNumber(iso: string): number | null {
  const m = DAY.exec(iso);
  if (!m) return null;
  return Math.round(Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3])) / 86400000);
}

/** Whole days from `from` to `to`. Null when one of them holds no day. */
export function dayDiff(to: string, from: string): number | null {
  const a = dayNumber(to), b = dayNumber(from);
  return a === null || b === null ? null : a - b;
}

/** "12 Jan", and "12 Jan 2028" when the year differs from the year of `asOf`. */
export function dayWord(iso: string, asOf?: string): string {
  const m = DAY.exec(iso);
  if (!m) return iso;
  const day = `${Number(m[3])} ${MONTHS[Number(m[2]) - 1] ?? m[2]}`;
  return asOf && asOf.slice(0, 4) !== m[1] ? `${day} ${m[1]}` : day;
}

/** The time as it is written in the text: "25 Dec, 12:54", with "UTC" when the text ends in Z. No clock and no time zone of the reader is used. */
export function timeWord(iso: string): string {
  const t = TIME.exec(iso);
  if (!t) return dayWord(iso);
  return `${dayWord(iso)}, ${t[1]}:${t[2]}${iso.endsWith('Z') ? ' UTC' : ''}`;
}

export type DueKey = 'overdue' | 'today' | 'soon' | 'later' | 'none';

const days = (n: number) => `${n} ${n === 1 ? 'day' : 'days'}`;

/** The key of the date chip and its words. A finished item and an estimate are never overdue. */
export function dueWords(date: string | null, asOf: string, kind: 'due' | 'estimate' = 'due', done = false): { key: DueKey; text: string } {
  if (date === null) return { key: 'none', text: 'No due date' };
  const n = dayDiff(date, asOf);
  if (n === null) return { key: 'none', text: date };
  if (done) return { key: 'later', text: dayWord(date, asOf) };
  if (n < 0) return kind === 'estimate' ? { key: 'later', text: `Estimate: ${days(-n)} past` } : { key: 'overdue', text: `${days(-n)} overdue` };
  if (n === 0) return { key: 'today', text: 'due today' };
  if (n <= 7) return { key: 'soon', text: n === 1 ? 'due tomorrow' : `in ${n} days` };
  return { key: 'later', text: dayWord(date, asOf) };
}

/** "first 12 Jan, moved 2 times". Empty when the date was never moved. */
export function historyWords(firstDate: string | null, moves: number, asOf: string): string {
  if (firstDate === null || moves < 1) return '';
  return `first ${dayWord(firstDate, asOf)}, moved ${moves === 1 ? 'once' : `${moves} times`}`;
}
