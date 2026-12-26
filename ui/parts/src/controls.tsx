// Filter bar, side panel and command. The first two stand on Base UI, which gives the keyboard: arrows in a menu, Escape, and the focus back to the button that opened it.
import { useState, type ReactNode } from 'react';
import { Dialog } from '@base-ui/react/dialog';
import { Menu } from '@base-ui/react/menu';
import { cx, type PartProps } from './marks.js';
import type { Chosen, FilterGroup } from './tasks.js';

export interface FilterBarProps extends PartProps {
  groups: readonly FilterGroup[];
  /** Chosen values for each group key. */
  chosen: Chosen;
  onChange: (chosen: Chosen) => void;
  /** Rows that the list shows now, and rows it shows without a filter. */
  shown: number;
  total: number;
  /** What is counted. */
  noun?: string;
}

/**
 * Moves the focus to the first control of the filter bar that stays: the button of the first filter.
 * "Clear filters" takes itself away, and without this the focus would fall back to the page. Gives `false` when the bar has no such control.
 */
export function focusFirstFilter(bar: { querySelector(selector: string): unknown } | null | undefined): boolean {
  const first = (bar?.querySelector('button[data-filter]') ?? null) as { focus?: () => void } | null;
  if (first === null || typeof first.focus !== 'function') return false;
  first.focus();
  return true;
}

export function FilterBar({ groups, chosen, onChange, shown, total, noun = 'tasks', className, id }: FilterBarProps) {
  const picked = Object.values(chosen).reduce((n, values) => n + values.length, 0);
  const clear = (bar: Element | null) => {
    // First the focus, then the change: the button that was pressed is gone after the change.
    focusFirstFilter(bar);
    onChange({});
  };
  const toggle = (group: string, value: string, on: boolean) => {
    const before = chosen[group] ?? [];
    onChange({ ...chosen, [group]: on ? [...before.filter((v) => v !== value), value] : before.filter((v) => v !== value) });
  };
  return (
    <div id={id} className={cx('cfc-row', 'cfc-filters', className)} role="group" aria-label="Filters">
      {groups.map((g) => {
        const on = chosen[g.key] ?? [];
        return (
          <Menu.Root key={g.key}>
            <Menu.Trigger className="cfc-btn" data-filter={g.key}>
              <span>{g.label}</span>
              {on.length > 0 ? <span className="cfc-count">{on.length}<span className="cfc-vh"> chosen</span></span> : null}
              <i className="cfc-icon" data-icon="chevron-down" aria-hidden="true" />
            </Menu.Trigger>
            <Menu.Portal>
              <Menu.Positioner className="cfc-float" sideOffset={6} align="start">
                <Menu.Popup className="cfc-menu" aria-label={g.label}>
                  {g.options.map((o) => (
                    <Menu.CheckboxItem key={o.value} checked={on.includes(o.value)} onCheckedChange={(next) => toggle(g.key, o.value, next)} closeOnClick={false} data-zero={o.count === 0 ? '' : undefined}>
                      <span className="cfc-grow">{o.label}</span>
                      <span className="cfc-quiet cfc-num">{o.count}</span>
                    </Menu.CheckboxItem>
                  ))}
                </Menu.Popup>
              </Menu.Positioner>
            </Menu.Portal>
          </Menu.Root>
        );
      })}
      <span className="cfc-quiet cfc-num" role="status">{picked > 0 ? `${shown} of ${total} ${noun}` : `${total} ${noun}`}</span>
      {picked > 0 ? <button type="button" className="cfc-btn" data-variant="quiet" data-size="s" onClick={(event) => clear(event.currentTarget.closest('.cfc-filters'))}>Clear filters</button> : null}
    </div>
  );
}

export interface CommandProps extends PartProps {
  /** The command as one line. It is shown and copied unchanged, and never run. */
  command: string;
  /** What the command does, as the name of the text for a screen reader: "Answer the request". */
  label?: string;
}

const NOT_COPIED = 'Not copied. Select the command and copy it.';

/** A command to copy into a terminal. The button copies the exact text and says whether that worked. */
export function Command({ command, label = 'Command', className, id }: CommandProps) {
  const [said, setSaid] = useState('');
  const copy = () => {
    const done = typeof navigator === 'undefined' ? undefined : navigator.clipboard?.writeText(command);
    if (!done) { setSaid(NOT_COPIED); return; }
    done.then(() => setSaid('Copied'), () => setSaid(NOT_COPIED));
  };
  return (
    <div id={id} className={cx('cfc-command', className)}>
      {/* The text can be wider than its place. With tabIndex the keyboard can scroll it. */}
      <pre className="cfc-term" tabIndex={0} aria-label={label}><code>{command}</code></pre>
      <button type="button" className="cfc-btn" data-size="s" onClick={copy}>Copy command</button>
      <span className="cfc-quiet" role="status">{said}</span>
    </div>
  );
}

export interface SidePanelProps extends PartProps {
  open: boolean;
  /** Escape, the Close button and a click beside the panel call it. */
  onClose: () => void;
  /** The heading of the panel, and its name for a screen reader. */
  title: string;
  children?: ReactNode;
}

/** A panel at the side of the window, and at its foot below 520 px. While it is open the focus stays inside; on close it returns to the element that had it. */
export function SidePanel({ open, onClose, title, children, className, id }: SidePanelProps) {
  return (
    <Dialog.Root open={open} onOpenChange={(next) => { if (!next) onClose(); }}>
      <Dialog.Portal>
        <Dialog.Backdrop className="cfc-side-back" />
        <Dialog.Popup id={id} className={cx('cfc-panel', 'cfc-side', className)}>
          <div className="cfc-side-h">
            <Dialog.Title className="cfc-h3">{title}</Dialog.Title>
            <Dialog.Close className="cfc-ib" aria-label="Close" data-size="s">
              <i className="cfc-icon" data-icon="x" aria-hidden="true" />
            </Dialog.Close>
          </div>
          {children}
        </Dialog.Popup>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
