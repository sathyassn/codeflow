/* Presses every filter, menu, date block and view of a page and compares it with the page as it was. Used by test_behaviour.py. Never load it on a real page.
   cfProof() gives a list of { ok, words }. */
window.cfProof = () => {
  const out = [], say = (ok, words) => out.push({ ok: !!ok, words }), all = (s, e = document) => [...e.querySelectorAll(s)];
  const GROUP = '.cfc-fold, .cfc-column, [data-cf-part]', head = g => g.querySelector(':scope > :is(summary, h2, h3, h4)');
  const rows = e => all('[data-cf-row]', e), key = r => r.dataset.id || r;
  // all that a reader sees of a list: rows, groups, counts, open or closed
  const look = root => JSON.stringify({ rows: rows(root).map(r => [r.dataset.id || r.textContent.slice(0, 40), r.hidden]), groups: all(GROUP, root).filter(g => rows(g).length || g.matches('.cfc-column')).map(g => [g.hidden, g.open, head(g) && [...head(g).querySelectorAll('.cfc-count, .cfc-fold-sum > *')].map(x => [x.hidden, x.textContent])]), count: document.querySelector(`[data-cf-count="${root.id}"]`)?.textContent });
  const press = b => b.click(), name = b => (b.getAttribute('aria-label') || b.textContent).trim().replace(/\s+/g, ' ').slice(0, 40);
  const lists = [...new Set(all('[data-cf-filter]').map(b => b.dataset.cfFilter))].map(i => document.getElementById(i)).filter(Boolean);
  const fits = (root, b) => { // what a pressed filter must show: its rows, and only groups that have one, with "x of y" in the header
    const l = rows(root), good = l.every(r => r.hidden === ((r.dataset[b.dataset.by] ?? '') !== b.dataset.v)), gs = all(GROUP, root).filter(g => rows(g).length);
    const shut = gs.every(g => g.matches('.cfc-column') || g.hidden === !rows(g).some(r => !r.hidden));
    const said = gs.every(g => { const c = head(g)?.querySelector(':scope > .cfc-count'), x = rows(g); return !c || c.textContent === `${x.filter(r => !r.hidden).length} of ${x.length}`; });
    return good && shut && said;
  };
  for (const root of lists) {
    const id = root.id, start = look(root), buttons = all(`[data-cf-filter="${id}"]`);
    let bad = [], back = [], wrong = [];
    for (const a of buttons) { press(a); if (!fits(root, a)) bad.push(name(a)); press(a); if (look(root) !== start) back.push(name(a)); }
    say(!bad.length, `${id}: each filter shows its own rows, groups and counts` + (bad.length ? ', wrong: ' + bad : ''));
    for (const a of buttons) for (const b of buttons) if (a !== b) { press(a); press(a); press(b); press(b); if (look(root) !== start) wrong.push(name(a) + ' then ' + name(b)); }
    say(!back.length && !wrong.length, `${id}: filter on, off, other filter on, off: all rows and groups are back, counts right` + (wrong.length || back.length ? ', wrong: ' + [...back, ...wrong].slice(0, 3) : ''));
    // two at once, taken away one after the other
    const two = buttons.filter(b => b.dataset.by !== buttons[0].dataset.by)[0];
    if (two) { press(buttons[0]); press(two); press(buttons[0]); const only = fits(root, two); press(two); say(only && look(root) === start, `${id}: two filters at once, taken away one by one`); }
    // the number on a filter or a date block is the number of rows it shows
    const off = buttons.filter(b => { const n = (b.querySelector(':scope > b, :scope > i, :scope > .cfc-num')?.textContent || '').trim(); return /^\d+$/.test(n) && +n !== new Set(rows(root).filter(r => (r.dataset[b.dataset.by] ?? '') === b.dataset.v).map(key)).size; });
    say(!off.length, `${id}: every number on a filter is the number of its rows` + (off.length ? ', wrong: ' + off.map(name) : ''));
    const clear = document.querySelector(`[data-cf-clear="${id}"]`);
    if (clear) { const h0 = clear.hidden; press(buttons[0]); const h1 = clear.hidden; press(clear); say(h0 && !h1 && clear.hidden && look(root) === start, `${id}: "Show all" takes every filter away`); }
    const find = document.querySelector(`[data-cf-find="${id}"]`);
    if (find) { const set = v => { find.value = v; find.dispatchEvent(new Event('input', { bubbles: true })); }; set('no such task at all'); const none = document.querySelector(`[data-cf-none="${id}"]`), seen = none && !none.hidden; set(''); say((!none || seen) && look(root) === start, `${id}: a word that nothing has, then no word: all is back`); }
  }
  // headers count their rows
  const own = g => rows(g).filter(r => r.closest('.cfc-win') === g.closest('.cfc-win')); // a drawing inside a group has rows of its own
  for (const g of all('.cfc-fold, .cfc-column')) { const c = head(g)?.querySelector(':scope > .cfc-count'), n = own(g).length + all('[data-cf-rest]', g).reduce((a, x) => a + +x.dataset.cfRest, 0); if (c && own(g).length && c.textContent !== String(n)) say(false, `the header "${name(head(g))}" counts ${c.textContent}, it has ${n} rows`); }
  // group by
  for (const id of new Set(all('[data-cf-group]').map(b => b.dataset.cfGroup))) {
    const root = document.getElementById(id), start = look(root), buttons = all(`[data-cf-group="${id}"]`), own = buttons.find(b => b.getAttribute('aria-pressed') === 'true'), bad = [], n = rows(root).length;
    const list = root.closest('[data-cf-list]')?.id || id, any = document.querySelector(`[data-cf-filter="${list}"]`);
    for (const b of buttons) {
      press(b); const gs = all('.cfc-fold, .cfc-column', root).filter(g => rows(g).length), k = b.dataset.v;
      if (rows(root).length !== n || gs.length !== new Set(rows(root).map(r => r.dataset[k] ?? '')).size || !gs.every(g => new Set(rows(g).map(r => r.dataset[k] ?? '')).size === 1 && head(g).querySelector('.cfc-count').textContent === String(rows(g).length))) bad.push(name(b));
      if (any) { press(any); if (!fits(document.getElementById(list), any)) bad.push(name(b) + ' with a filter'); press(any); }
      if (own) { press(own); if (look(root) !== start) bad.push(name(b) + ' and back'); }
    }
    say(own && !bad.length, `${id}: grouped by ${buttons.map(name).join(', ')}, and back` + (bad.length ? ', wrong: ' + bad : ''));
  }
  // views
  for (const g of all('[data-cf-view]')) { const r = document.getElementById(g.dataset.cfView); if (!r) continue; const k = 'data-in' + (g.dataset.set ? '-' + g.dataset.set : ''), l = all(':scope > button', g), was = l.find(b => b.getAttribute('aria-pressed') === 'true');
    const ok = l.every(b => { press(b); const p = all(`[${k}]`, r); return p.some(x => !x.hidden) && p.every(x => x.hidden === !x.getAttribute(k).split(' ').includes(b.dataset.v)); }); if (was) press(was); say(ok, `${g.dataset.cfView}: ${l.map(name).join(', ')} each show their own part`); }
  // an answer: the focus stays in the card, on the way back
  for (const q of all('.cfc-ask')) { const a = q.querySelector('[data-cf-answer]'), u = q.querySelector('[data-cf-undo]'); if (!a || !u || !q.getClientRects().length) continue; a.focus(); press(a); const at = document.activeElement === u; press(u); say(at && document.activeElement === a, `${q.id}: after an answer the focus stands on "${name(u)}", after that on the option again`); }
  return out;
};
