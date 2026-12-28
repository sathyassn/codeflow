/* Delivers the storage of the browser late on purpose, as some browsers do right after a reload, and looks whether a page then loses what a person had stored.
   Used by test_behaviour.py. Load it in <head> before settings.js. Never load it on a real page.
   data-visit: "open" only opens the page, "press" changes two things while the storage still looks empty, "new" is a first visit with nothing stored.
   data-shut: the id of a group that starts open and is stored closed. data-press: the id of another group. Gives a list of { ok, words } in #cf-proof and window.cfLateProof. */
(() => {
  const c = window.cfLate || document.currentScript.dataset, LOOK = 'cf.appearance', FOLDS = 'cf.folds:' + location.pathname, P = Storage.prototype, get = P.getItem, put = P.setItem, t0 = Date.now(), wrote = [];
  const SAVED = JSON.stringify({ schema: 'appearance/1', theme: 'ember', mode: 'dark', text: 'large', otherTool: 7 }), SHUT = JSON.stringify({ [c.shut]: false });
  localStorage.clear(); if (c.visit !== 'new') { put.call(localStorage, LOOK, SAVED); put.call(localStorage, FOLDS, SHUT); }
  let empty = true, at = 0;
  P.getItem = function (k) { return empty ? null : get.call(this, k); };
  P.setItem = function (k, v) { wrote.push(k + ' after ' + (Date.now() - t0) + ' ms'); put.call(this, k, v); };
  const deliver = () => { if (empty) { empty = false; at = Date.now() - t0; } }; setTimeout(deliver, 700);
  const press = () => { document.querySelector('[data-cf-settings]').click(); document.querySelector('.cfc-set [data-k="density"][data-v="compact"]').click(); };
  const now = k => JSON.parse(get.call(localStorage, k) || 'null'), open = i => document.getElementById(i).open;
  addEventListener('DOMContentLoaded', () => {
    let was; setTimeout(() => { was = open(c.press); if (c.visit === 'press') { press(); document.querySelector(`#${CSS.escape(c.press)} > summary`).click(); } }, 0); setTimeout(deliver, 150);
    setTimeout(() => {
      const D = document.documentElement.dataset, out = [], say = (ok, words) => out.push({ ok: !!ok, words }), look = now(LOOK), folds = now(FOLDS);
      if (c.visit === 'open') {
        say(get.call(localStorage, LOOK) === SAVED && get.call(localStorage, FOLDS) === SHUT && !wrote.length, `late storage: opening the page writes nothing${wrote.length ? ', but it wrote ' + wrote : ''}`);
        say(D.cfLook === 'ember' && D.cfTheme === 'dark' && D.cfText === 'large', 'late storage: the stored settings are read again and shown');
        say(!open(c.shut), 'late storage: a group that was closed is closed again');
      } else if (c.visit === 'press') {
        say(look?.density === 'compact' && look.theme === 'ember' && look.mode === 'dark' && look.text === 'large' && look.otherTool === 7, 'late storage: a setting changed too early is added, the stored ones stay');
        say(folds?.[c.shut] === false && folds[c.press] === !was, 'late storage: a group pressed too early is added, the stored one stays');
        say(D.cfDensity === 'compact' && D.cfLook === 'ember' && open(c.press) === !was && !open(c.shut), 'late storage: the page shows both');
      } else {
        say(!wrote.length && localStorage.length === 0, `first visit: opening the page writes nothing${wrote.length ? ', but it wrote ' + wrote : ''}`); press();
        say(Object.keys(now(LOOK) || {}).sort().join() === 'density,schema', 'first visit: only the changed setting is written');
      }
      out.push({ ok: at < 900, words: `the storage came after ${at} ms, within the first second` });
      window.cfLateProof = out; const p = document.createElement('pre'); p.id = 'cf-proof'; p.textContent = JSON.stringify(out); document.body.append(p);
    }, 1500);
  });
})();
