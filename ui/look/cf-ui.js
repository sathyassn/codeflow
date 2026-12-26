/* cf-ui behaviour: folds that remember, views, filters, groups, sorting, answers. Load it with defer. The page reads well without it. */
(() => {
  const $ = (s, e = document) => [...e.querySelectorAll(s)], keep = 'cf.folds:' + location.pathname;
  // What a person chose, kept in the browser. Right after a reload a browser can hand out an empty storage for a moment. So nothing is written on opening,
  // a missing name is read again for one second, and a choice made in that second waits and is then added to what was stored. The same lines stand in settings.js and cf-ui.js.
  const kept = (key, fix, got) => {
    const read = () => { try { const j = JSON.parse(localStorage.getItem(key)); return j && typeof j === 'object' ? fix(j) : null; } catch { return null; } };
    let own = [], sure = read() !== null; const born = Date.now();
    const all = () => own.reduce((j, f) => ({ ...j, ...f(j) }), read() || {});
    const write = () => { if (own.length) try { localStorage.setItem(key, JSON.stringify(all())); own = []; } catch { /* storage is closed: the choice holds for this visit */ } };
    const look = end => { if (sure) return; const came = read() !== null; if (!came && end !== true) return; sure = true; write(); if (came) got(); };
    if (!sure) { setTimeout(look, 60); setTimeout(look, 300); setTimeout(look, 1000, true); addEventListener('pagehide', () => look(Date.now() - born > 500)); }
    return { all, put: f => { own.push(f); look(); if (sure) write(); } };
  };
  const store = kept(keep, j => j, () => { recall(); reach(false); }), note = part => store.put(() => part);
  // Fold groups. An id makes a group remember its state, once a person pressed its header. A group that starts open, or that an address or a filter opened, is not written.
  $('.cfc-fold[id]').forEach(d => d.addEventListener('toggle', () => { if (!('auto' in d.dataset)) label(d.closest('.cfc-folds')); }));
  addEventListener('click', e => { const s = e.target.closest?.('summary'), d = s?.parentElement; if (e.defaultPrevented || !d?.matches('.cfc-fold[id]') || 'auto' in d.dataset || e.target.closest('a, button, input, select, textarea, label')) return; note({ [d.id]: !d.open }); });
  const label = g => { const b = g?.querySelector(':scope > .cfc-row [data-cf-foldall]'); if (b) b.textContent = $(':scope > .cfc-fold', g).some(d => d.open) ? 'Collapse all' : 'Expand all'; };
  $('.cfc-folds').forEach(label);
  // An address that points into a closed fold opens it.
  const reach = go => { const e = location.hash.length > 1 && document.getElementById(decodeURIComponent(location.hash.slice(1))); for (let x = e; x; x = x.parentElement) if (x.tagName === 'DETAILS') x.open = true; if (e && go !== false) e.scrollIntoView(); };
  // The menu: open or a rail of icons. The choice is remembered.
  const navKey = s => '#nav' + (s.id ? ':' + s.id : '');
  const nav = (s, b) => { const mem = store.all(), f = navKey(s) in mem ? mem[navKey(s)] : s.dataset.nav === 'folded'; s.dataset.nav = f ? 'folded' : 'open'; b.setAttribute('aria-expanded', String(!f)); b.setAttribute('aria-label', f ? 'Expand sidebar' : 'Collapse sidebar'); b.dataset.tip = (f ? 'Expand sidebar' : 'Collapse sidebar') + '  ['; };
  function recall() { const mem = store.all(); $('.cfc-fold[id]').forEach(d => { if (d.id in mem && !('auto' in d.dataset)) d.open = mem[d.id]; }); $('[data-cf-nav]').forEach(b => nav(b.closest('.cfc-shell'), b)); }
  recall(); addEventListener('hashchange', reach); if (location.hash) reach();
  // ---- filters. A row is judged by itself, a group by its rows. Never judge a row by its group: a hidden group would then stay hidden for good.
  const rowsOf = e => $('[data-cf-row]', e), GROUP = '.cfc-fold, .cfc-column, [data-cf-part]', headOf = g => g.querySelector(':scope > :is(summary, h2, h3, h4)');
  const first = new WeakMap(); // what a header said before any filter: the count and the facts beside it
  function header(g, l, on) {
    const h = headOf(g), c = h?.querySelector(':scope > .cfc-count'), facts = h ? $(':scope > .cfc-fold-sum > *', h) : [];
    if (!first.has(g)) first.set(g, { c: c?.textContent, f: facts.map(x => [x, x.hidden, x.querySelector('b')?.textContent]) });
    const was = first.get(g), see = l.filter(r => !r.hidden); if (c) c.textContent = on ? `${see.length} of ${l.length}` : was.c;
    // <span data-cf-sum="due:overdue"><b>1</b> overdue</span> is counted again. A fact without data-cf-sum cannot be counted, so it hides while a filter is on.
    was.f.forEach(([x, h0, w]) => { const [k, v] = (x.dataset.cfSum || '').split(':'), n = k ? see.filter(r => r.dataset[k] === v).length : 0, t = x.querySelector('b'); x.hidden = on ? !n : h0; if (t) t.textContent = on && k ? n : w; });
  }
  function filter(id) {
    const root = document.getElementById(id); if (!root) return; const by = {}, mine = $(`[data-cf-filter="${id}"]`);
    mine.filter(b => b.getAttribute('aria-pressed') === 'true').forEach(b => (by[b.dataset.by] ??= new Set()).add(b.dataset.v));
    const q = (document.querySelector(`[data-cf-find="${id}"]`)?.value || '').trim().toLowerCase(), on = !!q || Object.keys(by).length > 0, all = rowsOf(root);
    all.forEach(r => { r.hidden = !(Object.entries(by).every(([k, v]) => v.has(r.dataset[k] ?? '')) && (!q || r.textContent.toLowerCase().includes(q))); });
    $(GROUP, root).forEach(g => { const l = rowsOf(g); if (!l.length) return; const hit = l.some(r => !r.hidden); if (!g.matches('.cfc-column')) {
      g.hidden = !hit; if (g.matches('[data-cf-part]')) return; if (on && hit && !g.open) { g.dataset.auto = ''; g.open = true; } else if (!on && 'auto' in g.dataset) { g.open = false; delete g.dataset.auto; } }
      header(g, l, on); });
    // the same task may stand in the board and in the list: count it once
    const one = l => new Set(l.map(r => r.dataset.id || r)).size, n = one(all.filter(r => !r.hidden)), t = one(all), say = document.querySelector(`[data-cf-count="${id}"]`), none = document.querySelector(`[data-cf-none="${id}"]`);
    if (say) say.textContent = n === t ? `${n}` : `${n} of ${t}`; if (none) none.hidden = n > 0; $(`[data-cf-clear="${id}"]`).forEach(b => b.hidden = !on);
    new Set(mine.map(b => b.closest('.cfc-pop')).filter(Boolean)).forEach(p => { const c = p.querySelector('[data-cf-picked]'), k = $('[data-cf-filter][aria-pressed="true"]', p).length; if (c) { c.textContent = k; c.hidden = !k; } });
  }
  // ---- sorting: inside each group, and again after the groups changed
  function sort(root, k, up) {
    root.dataset.sort = k + (up ? ':up' : ':down'); $('[data-cf-sort]', root).forEach(x => x.dataset.cfSort === k ? x.setAttribute('aria-sort', up ? 'ascending' : 'descending') : x.removeAttribute('aria-sort'));
    new Set(rowsOf(root).map(r => r.parentNode)).forEach(h => $(':scope > [data-cf-row]', h).sort((x, y) => (up ? 1 : -1) * String(x.dataset[k] ?? '').localeCompare(String(y.dataset[k] ?? ''), 'en', { numeric: true })).forEach(r => h.append(r)));
  }
  // ---- group by. <button data-cf-group="id" data-v="epic" data-names='{"":"No epic"}'> puts the rows of #id into groups by data-epic.
  // data-names gives words and order to the values. The groups of the page itself come back when its own way (data-group on #id) is chosen again.
  const start = new WeakMap();
  function group(id, k, names) {
    const root = document.getElementById(id); if (!root) return; const now = $('.cfc-fold, .cfc-column', root).filter(g => rowsOf(g).length || first.has(g) || g.matches('.cfc-column')); if (!now.length) return;
    if (!start.has(root)) start.set(root, { k: root.dataset.group || '', l: now.map(g => { const l = rowsOf(g); return [g, l, l[0]?.parentNode || g]; }) }); const own = start.get(root), at = document.createComment(''), rows = own.l.flatMap(x => x[1]);
    now[0].before(at); now.forEach(g => g.remove());
    let next; if (k === own.k) next = own.l.map(([g, l, h]) => { l.forEach(r => h.append(r)); return g; });
    else { const col = own.l[0][0].matches('.cfc-column'), order = Object.keys(names).sort((x, y) => /^\d+$/.test(x + y) ? y - x : 0), vals = [...new Set(rows.map(r => r.dataset[k] ?? ''))].sort((x, y) => { const a = order.indexOf(x), b = order.indexOf(y); return (a < 0 ? 1e3 : a) - (b < 0 ? 1e3 : b) || x.localeCompare(y, 'en', { numeric: true }); });
      const facts = [...new Map(own.l.flatMap(([g]) => $('[data-cf-sum]', headOf(g))).map(x => [x.dataset.cfSum, x])).values()];
      next = vals.map((v, i) => { const l = rows.filter(r => (r.dataset[k] ?? '') === v), g = document.createElement(col ? 'section' : 'details'), h = document.createElement(col ? headOf(own.l[0][0]).tagName : 'summary'), b = document.createElement(col ? 'span' : 'b'), c = document.createElement('span');
        g.className = col ? 'cfc-column' : 'cfc-fold'; if (!col) { g.id = `${id}-${k}-${i}`; g.open = i < 3; } b.textContent = names[v] ?? (v || 'None'); c.className = 'cfc-count'; c.textContent = l.length; h.append(b, c);
        if (!col && facts.length) { const s = document.createElement('span'); s.className = 'cfc-fold-sum'; facts.forEach(f => { const [fk, fv] = f.dataset.cfSum.split(':'), n = l.filter(r => r.dataset[fk] === fv).length; if (fk === k) return; const x = f.cloneNode(true); x.hidden = !n; x.querySelector('b').textContent = n; s.append(x); }); h.append(s); }
        const box = own.l.find(x => x[1].length)?.[2], in1 = box && box !== own.l.find(x => x[1].length)[0] ? box.cloneNode(false) : g; g.append(h); if (in1 !== g) g.append(in1); in1.append(...l); return g; }); }
    at.replaceWith(...next); root.querySelector('.cfc-board')?.style.setProperty('--cols', next.length); if (root.matches('.cfc-board')) root.style.setProperty('--cols', next.length);
    root.dataset.group = k; if (root.dataset.sort) { const [s, d] = root.dataset.sort.split(':'); sort(root, s, d === 'up'); } const f = root.closest('[data-cf-list]')?.id || id; filter(f); label(root.querySelector('.cfc-folds'));
  }
  addEventListener('input', e => { const f = e.target.closest?.('[data-cf-find]'); if (f) filter(f.dataset.cfFind); });
  addEventListener('click', e => {
    const t = s => e.target.closest?.(s); let b;
    if (b = t('[data-cf-foldall]')) { const g = b.closest('.cfc-folds'), l = $(':scope > .cfc-fold', g), open = !l.some(d => d.open); l.forEach(d => { d.open = open; }); note(Object.fromEntries(l.filter(d => d.id).map(d => [d.id, open]))); label(g); return; }
    // One choice of several: <span class="cfc-seg" data-cf-view="id"><button data-v="a">. Parts of #id say data-in="a b".
    if ((b = t('[data-cf-view] > button'))) { const g = b.parentNode; $('button', g).forEach(x => x.setAttribute('aria-pressed', String(x === b))); const r = document.getElementById(g.dataset.cfView); if (r) { const k = g.dataset.set || ''; $(`[data-in${k ? '-' + k : ''}]`, r).forEach(x => x.hidden = !x.getAttribute('data-in' + (k ? '-' + k : '')).split(' ').includes(b.dataset.v)); r.setAttribute('data-view' + (k ? '-' + k : ''), b.dataset.v); } const m = b.closest('.cfc-pop'), w = m?.querySelector('[data-cf-name]'); if (w) { w.textContent = b.textContent; m.open = false; m.querySelector('summary').focus(); } return; }
    if (b = t('[data-cf-filter]')) { const on = b.getAttribute('aria-pressed') !== 'true'; $(`[data-cf-filter="${b.dataset.cfFilter}"][data-by="${b.dataset.by}"]`).forEach(x => { if (x.dataset.v === b.dataset.v) x.setAttribute('aria-pressed', String(on)); }); filter(b.dataset.cfFilter); return; }
    if (b = t('[data-cf-clear]')) { const id = b.dataset.cfClear, f = document.querySelector(`[data-cf-find="${id}"]`); $(`[data-cf-filter="${id}"]`).forEach(x => x.setAttribute('aria-pressed', 'false')); if (f) f.value = ''; filter(id); (f || document.querySelector(`[data-cf-filter="${id}"]`))?.focus(); return; }
    if (b = t('[data-cf-group]')) { const p = b.closest('.cfc-pop'), w = p?.querySelector('[data-cf-name]'); $(`[data-cf-group="${b.dataset.cfGroup}"]`).forEach(x => x.setAttribute('aria-pressed', String(x === b))); if (w) w.textContent = b.textContent; group(b.dataset.cfGroup, b.dataset.v, JSON.parse(b.dataset.names || '{}')); if (p) { p.open = false; p.querySelector('summary').focus(); } return; }
    if (b = t('[data-cf-sort]')) { sort(b.closest('.cfc-rows'), b.dataset.cfSort, b.getAttribute('aria-sort') !== 'ascending'); return; }
    if (b = t('[data-cf-nav]')) { const s = b.closest('.cfc-shell'); note({ [navKey(s)]: s.dataset.nav !== 'folded' }); nav(s, b); return; }
    // An answer on a sample page: it is saved and says that nothing is sent. A real page sends "cf:answer" on to its own service and sets the steps.
    if (b = t('[data-cf-answer]')) { const q = b.closest('.cfc-ask'); q.querySelectorAll('[data-when]').forEach(x => x.hidden = x.dataset.when !== 'saved'); const w = q.querySelector('[data-cf-said]'); if (w) w.textContent = b.dataset.cfAnswer; q.dispatchEvent(new CustomEvent('cf:answer', { bubbles: true, detail: { id: q.id, value: b.dataset.cfAnswer } })); q.dataset.said = b.dataset.cfAnswer; q.querySelector('[data-cf-undo]')?.focus(); return; }
    if (b = t('[data-cf-undo]')) { const q = b.closest('.cfc-ask'); q.querySelectorAll('[data-when]').forEach(x => x.hidden = x.dataset.when !== 'open'); $('[data-cf-answer]', q).find(x => x.dataset.cfAnswer === q.dataset.said)?.focus(); return; }
  });
  // A small menu closes when you press beside it or on Escape.
  // an open menu stays inside its window
  addEventListener('toggle', e => { const p = e.target, m = p.matches?.('.cfc-pop[open]') && p.querySelector('.cfc-menu'); if (!m) return; m.style.translate = ''; const r = m.getBoundingClientRect(), over = r.right + 8 - (p.closest('.cfc-win') || document.documentElement).getBoundingClientRect().right; if (over > 0) m.style.translate = `${-over / (m.currentCSSZoom || 1)}px`; }, true);
  addEventListener('pointerdown', e => $('.cfc-pop[open]').forEach(p => { if (!p.contains(e.target)) p.open = false; }));
  addEventListener('keydown', e => { if (e.key === 'Escape') $('.cfc-pop[open]').forEach(p => { p.open = false; p.querySelector('summary').focus(); }); });
  addEventListener('keydown', e => { if (e.key === '[' && !e.target.closest?.('input, textarea, [contenteditable]')) document.querySelector('[data-cf-nav]')?.click(); });
  // a filter that is pressed from the start
  new Set($('[data-cf-filter][aria-pressed="true"]').map(b => b.dataset.cfFilter)).forEach(filter);
})();
