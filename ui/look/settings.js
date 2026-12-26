/* cf-ui settings: the gear and its panel, the same on every page. Load it in <head> without defer, so the page never flashes.
   A page needs one button: <button class="cfc-ib" data-cf-settings aria-label="Settings"><i class="cfc-icon" data-icon="settings"></i></button>
   To show fewer rows, name those that have an effect: data-cf-settings="theme mode text zoom". File format: appearance/1. */
(() => {
  const KEY = 'cf.appearance', R = document.documentElement, dark = matchMedia('(prefers-color-scheme: dark)');
  const START = { schema: 'appearance/1', theme: 'clear', mode: 'system', text: 'normal', zoom: 100, density: 'comfortable', width: 'full', topBar: 'plain', motion: 'system' };
  const metaLooks = document.querySelector('meta[name="cf-looks"]')?.content;
  const LOOKS = (metaLooks || 'clear=Clear,mulberry=Mulberry,almanac=Almanac,console=Console,ember=Ember').split(',').map(x => x.trim().split('='));
  const ROWS = [
    ['mode', 'Appearance', [['light', 'Light'], ['system', 'System'], ['dark', 'Dark']]],
    ['text', 'Text size', [['small', 'Small'], ['normal', 'Normal'], ['large', 'Large'], ['larger', 'Larger']]],
    ['zoom', 'Zoom', [[90, '90 %'], [100, '100 %'], [110, '110 %'], [125, '125 %']]],
    ['density', 'Density', [['compact', 'Compact'], ['comfortable', 'Comfortable'], ['spacious', 'Spacious']]],
    ['width', 'Page width', [['narrow', 'Narrow'], ['full', 'Full width']]],
    ['topBar', 'Top bar', [['plain', 'Plain'], ['solid', 'Colour']]],
    ['motion', 'Animation', [['system', 'System'], ['off', 'Off']]]];
  // Words of files written before contract 8.0. They are read as the new ones and never written again.
  const WAS = { mode: { auto: 'system' }, density: { normal: 'comfortable', large: 'spacious' }, width: { reading: 'narrow', wide: 'full' }, motion: { auto: 'system', less: 'off' } };
  const CAN = { theme: LOOKS.map(l => l[0]), ...Object.fromEntries(ROWS.map(([k, , o]) => [k, o.map(x => x[0])])) };
  // A value this page does not know counts as absent; a field it does not know is kept for the next writer.
  const renamed = j => { const a = { ...j }; for (const k in WAS) if (k in a) a[k] = WAS[k][a[k]] ?? a[k]; return a; };
  const clean = j => { const a = { ...START, ...renamed(j) }; a.zoom = Number(a.zoom); for (const k in CAN) if (!CAN[k].includes(a[k])) a[k] = START[k]; return a; };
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
  const store = kept(KEY, j => (!j.schema || j.schema === START.schema ? renamed(j) : null), () => { a = now(); apply(); });
  // ?cf-theme=ember&cf-mode=dark&cf-text=large shows a page that way once, for a test or a picture. It is not kept.
  const once = Object.fromEntries([...new URLSearchParams(location.search)].filter(([k]) => k.startsWith('cf-')).map(([k, v]) => [k === 'cf-top-bar' ? 'topBar' : k.slice(3), v]));
  const now = () => clean({ ...store.all(), ...once }), panels = new Set(); let a = now();
  const apply = () => { const d = R.dataset; d.cfLook = a.theme; d.cfTheme = a.mode === 'system' ? (dark.matches ? 'dark' : 'light') : a.mode; d.cfText = a.text; d.cfZoom = a.zoom; d.cfDensity = a.density; d.cfWidth = a.width; d.cfBar = a.topBar; d.cfMotion = a.motion; panels.forEach(show); document.querySelectorAll('[data-cf-follow]').forEach(e => e.dataset.cfTheme = d.cfTheme); document.dispatchEvent(new CustomEvent('cf:appearance', { detail: { ...a } })); };
  // Only what a person changed is written. part: { theme: 'ember' }, or a function that gets the stored choices and gives the part.
  const set = part => { const f = j => renamed(typeof part === 'function' ? part(j) : part); for (const k in f(store.all())) delete once[k]; store.put(j => ({ schema: START.schema, ...f(j) })); a = now(); apply(); };
  function show(p) { p.querySelectorAll('[data-k]').forEach(b => b.setAttribute('aria-pressed', String(String(a[b.dataset.k]) === b.dataset.v))); p.querySelectorAll('.cfc-look').forEach(e => e.dataset.cfTheme = R.dataset.cfTheme); }
  const el = (t, c, w) => { const e = document.createElement(t); if (c) e.className = c; if (w) e.textContent = w; return e; };
  const btn = (k, v, w) => { const b = el('button', '', w); b.type = 'button'; b.dataset.k = k; b.dataset.v = v; b.onclick = () => set({ [k]: v }); return b; };
  function panel(only, close) {
    const p = el('div', 'cfc-set'), h = el('div', 'cfc-set-h'), has = k => !only.length || only.includes(k); p.setAttribute('role', 'dialog'); p.setAttribute('aria-label', 'Settings of this page'); h.append(el('b', '', 'Settings'));
    if (close) { const x = el('button', 'cfc-ib'); x.type = 'button'; x.dataset.variant = 'quiet'; x.dataset.size = 's'; x.setAttribute('aria-label', 'Close settings'); const i = el('i', 'cfc-icon'); i.dataset.icon = 'x'; x.append(i); x.onclick = close; h.append(x); } p.append(h);
    if (has('theme')) { const r = el('div', 'cfc-set-r'), g = el('div', 'cfc-looks'); g.setAttribute('role', 'group'); g.setAttribute('aria-label', 'Theme'); for (const [k, w] of LOOKS) { const b = btn('theme', k, ''), s = el('span', 'cfc-look', 'Aa'); s.dataset.cfLook = k; s.setAttribute('aria-hidden', 'true'); b.append(s, w); g.append(b); } r.append(el('span', '', 'Theme'), g); p.append(r); }
    let two = null; for (const [k, w, o] of ROWS) if (has(k)) { const r = el('div', 'cfc-set-r'), g = el('div', 'cfc-seg'); g.setAttribute('role', 'group'); g.setAttribute('aria-label', w); for (const [v, t] of o) g.append(btn(k, v, t)); r.append(el('span', '', w), g); if (k === 'width' || k === 'topBar') { if (!two) { two = el('div', 'cfc-set-2'); p.append(two); } two.append(r); } else p.append(r); }
    const f = el('div', 'cfc-set-f'), back = el('button', 'cfc-btn', 'Reset'), file = el('button', 'cfc-btn', 'Export file'); for (const b of [back, file]) { b.type = 'button'; b.dataset.size = 's'; b.dataset.variant = 'quiet'; f.append(b); }
    back.onclick = () => set(Object.fromEntries(['theme', ...ROWS.map(r => r[0])].filter(has).map(k => [k, START[k]])));
    file.onclick = () => { const u = URL.createObjectURL(new Blob([JSON.stringify(a, null, 2) + '\n'], { type: 'application/json' })), l = el('a'); l.href = u; l.download = 'appearance.json'; l.click(); setTimeout(() => URL.revokeObjectURL(u), 1000); };
    p.append(f); panels.add(p); show(p); return p;
  }
  function wire(b) {
    let p = null; b.dataset.on = ''; b.setAttribute('aria-haspopup', 'dialog'); b.setAttribute('aria-expanded', 'false');
    const only = (b.dataset.cfSettings || '').split(/\s+/).filter(Boolean);
    const shut = back => { if (!p || p.hidden) return; p.hidden = true; b.setAttribute('aria-expanded', 'false'); if (back !== false) b.focus(); };
    b.addEventListener('click', () => { if (!p) { p = panel(only, () => shut()); p.hidden = true; document.body.append(p); p.addEventListener('keydown', e => { if (e.key === 'Escape') { e.stopPropagation(); shut(); } }); } if (!p.hidden) return shut(); p.hidden = false; b.setAttribute('aria-expanded', 'true'); (p.querySelector('[aria-pressed="true"]') || p.querySelector('button')).focus({ preventScroll: true }); });
    addEventListener('pointerdown', e => { if (p && !p.hidden && !p.contains(e.target) && !b.contains(e.target)) shut(false); });
    addEventListener('keydown', e => { if (e.key === 'Escape') shut(); });
  }
  dark.addEventListener('change', apply); addEventListener('storage', e => { if (e.key === KEY) { a = now(); apply(); } });
  window.cfSettings = { get: () => ({ ...a }), set, panel: (rows = []) => { const p = panel(rows); p.dataset.static = ''; p.setAttribute('role', 'group'); return p; } };
  apply();
  const go = () => { apply(); document.querySelectorAll('[data-cf-settings]').forEach(wire); document.querySelectorAll('[data-cf-settings-here]').forEach(h => h.append(window.cfSettings.panel())); };
  document.readyState === 'loading' ? addEventListener('DOMContentLoaded', go) : go();
})();
