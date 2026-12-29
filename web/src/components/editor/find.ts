import { EditorView, keymap, Panel, runScopeHandlers, ViewUpdate } from '@codemirror/view';
import { EditorState, Prec } from '@codemirror/state';
import { closeSearchPanel, findNext, findPrevious, getSearchQuery, openSearchPanel, replaceAll, replaceNext, search, SearchQuery, setSearchQuery } from '@codemirror/search';

// The find widget: a small box in the top right corner, like in Monaco/VS Code.

const COUNT_LIMIT = 2000;
const svg = (d: string) => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
const ICONS = {
  chevron: svg('<path d="m9 6 6 6-6 6"/>'),
  up: svg('<path d="M12 19V5M6 11l6-6 6 6"/>'),
  down: svg('<path d="M12 5v14M6 13l6 6 6-6"/>'),
  close: svg('<path d="M18 6 6 18M6 6l12 12"/>'),
};

function button(title: string, html: string, onClick: () => void, cls = '') {
  const b = document.createElement('button');
  b.type = 'button';
  b.className = `find-btn ${cls}`;
  b.title = title;
  b.setAttribute('aria-label', title);
  b.innerHTML = html;
  b.onclick = onClick;
  return b;
}

function input(placeholder: string) {
  const i = document.createElement('input');
  i.className = 'find-input';
  i.placeholder = placeholder;
  i.setAttribute('aria-label', placeholder);
  i.spellcheck = false;
  i.autocomplete = 'off';
  return i;
}

/** Set by `openReplace` so the widget opens with its replace row. */
let wantReplace = false;

function createFind(view: EditorView): Panel {
  let q = getSearchQuery(view.state);
  const opts = { caseSensitive: q.caseSensitive, wholeWord: q.wholeWord, regexp: q.regexp };

  const find = input('Find');
  find.setAttribute('main-field', 'true'); // focused by openSearchPanel
  find.value = q.search;
  const repl = input('Replace');
  repl.value = q.replace;
  const count = document.createElement('span');
  count.className = 'find-count';
  count.setAttribute('aria-live', 'polite');

  const commit = () => {
    const next = new SearchQuery({ search: find.value, replace: repl.value, literal: !opts.regexp, ...opts });
    if (next.eq(q)) return;
    q = next;
    view.dispatch({ effects: setSearchQuery.of(next) });
    recount(view.state);
  };
  const toggle = (key: keyof typeof opts, title: string, label: string) => {
    const b = button(title, label, () => {
      opts[key] = !opts[key];
      b.setAttribute('aria-pressed', String(opts[key]));
      commit();
      find.focus();
    }, 'find-toggle');
    b.setAttribute('aria-pressed', String(opts[key]));
    return b;
  };
  const recount = (state: EditorState) => {
    const bad = q.search !== '' && !q.valid;
    find.classList.toggle('invalid', bad);
    if (!q.search || bad) return void (count.textContent = bad ? 'Invalid' : '');
    const sel = state.selection.main;
    let total = 0;
    let at = 0;
    const cur = q.getCursor(state) as Iterator<{ from: number; to: number }>;
    for (let r = cur.next(); !r.done && total < COUNT_LIMIT; r = cur.next()) {
      total++;
      if (r.value.from === sel.from && r.value.to === sel.to) at = total;
    }
    const more = total >= COUNT_LIMIT ? '+' : '';
    count.textContent = !total ? 'No results' : at ? `${at} of ${total}${more}` : `${total}${more} found`;
    find.classList.toggle('empty', total === 0);
  };

  const row1 = document.createElement('div');
  row1.className = 'find-row';
  const box = document.createElement('div');
  box.className = 'find-box';
  box.append(find, toggle('caseSensitive', 'Match case', 'Aa'), toggle('wholeWord', 'Whole word', '<u>ab</u>'), toggle('regexp', 'Regular expression', '.*'));
  row1.append(
    box,
    count,
    button('Previous match (Shift+Enter)', ICONS.up, () => findPrevious(view)),
    button('Next match (Enter)', ICONS.down, () => findNext(view)),
    button('Close (Esc)', ICONS.close, () => (closeSearchPanel(view), view.focus()))
  );
  const row2 = document.createElement('div');
  row2.className = 'find-row';
  const box2 = document.createElement('div');
  box2.className = 'find-box';
  box2.append(repl);
  row2.append(box2, button('Replace (Enter)', 'Replace', () => replaceNext(view), 'text'), button('Replace all', 'All', () => replaceAll(view), 'text'));

  const dom = document.createElement('div');
  dom.className = 'find-widget';
  const rows = document.createElement('div');
  rows.className = 'find-rows';
  rows.append(row1, row2);
  const expand = button('Toggle replace', ICONS.chevron, () => showReplace(!!row2.hidden), 'find-expand');
  const showReplace = (on: boolean) => {
    const can = on && !view.state.readOnly;
    row2.hidden = !can;
    expand.setAttribute('aria-expanded', String(can));
  };
  expand.hidden = view.state.readOnly;
  dom.append(expand, rows);
  showReplace(wantReplace);

  find.oninput = repl.oninput = commit;
  dom.onkeydown = (e) => {
    if (e.key === 'Enter' && (e.target === find || e.target === repl)) {
      e.preventDefault();
      if (e.target === repl) replaceNext(view);
      else (e.shiftKey ? findPrevious : findNext)(view);
    } else if (runScopeHandlers(view, e, 'search-panel')) e.preventDefault();
  };
  dom.addEventListener('find:replace', () => (showReplace(true), repl.focus()));

  return {
    dom,
    top: true,
    mount: () => {
      find.select();
      recount(view.state);
      if (wantReplace && q.search) repl.focus();
      wantReplace = false;
    },
    update: (u: ViewUpdate) => {
      const now = getSearchQuery(u.state);
      if (!now.eq(q)) {
        q = now;
        find.value = q.search;
        repl.value = q.replace;
      }
      if (u.docChanged || u.selectionSet || u.transactions.some((t) => t.effects.length)) recount(u.state);
    },
  };
}

export function openReplace(view: EditorView) {
  const open = view.dom.querySelector('.find-widget');
  if (open) open.dispatchEvent(new CustomEvent('find:replace'));
  else {
    wantReplace = true;
    openSearchPanel(view);
  }
  return true;
}

export const findWidget = [
  search({ top: true, createPanel: createFind, scrollToMatch: (r) => EditorView.scrollIntoView(r, { y: 'center' }) }),
  Prec.high(keymap.of([{ key: 'Mod-h', scope: 'editor search-panel', preventDefault: true, run: openReplace }])),
];
