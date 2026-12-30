import { useEffect, useMemo, useRef, useState } from 'preact/hooks';
import { Link, useLocation, useSearch } from 'wouter-preact';
import { ChevronLeft, Command, Map as MapIcon, Maximize2, Minimize2, Save, Search, WrapText } from 'lucide-preact';
import type { Text } from '@codemirror/state';
import { EditorView, keymap } from '@codemirror/view';
import { addCursorAbove, addCursorBelow, copyLineDown, deleteLine, moveLineDown, moveLineUp, redo, toggleComment, undo } from '@codemirror/commands';
import { openSearchPanel, selectSelectionMatches } from '@codemirror/search';
import { foldAll, indentUnit, unfoldAll } from '@codemirror/language';
import { files as api } from '@/api/client';
import { useServer } from './context';
import { useTitle, invalidate } from '@/lib/hooks';
import { ApiError } from '@/lib/http';
import { toast } from '@/lib/toast';
import { basename, dirname, normalize } from '@/lib/files';
import { Button, ErrorBlock, Loading, Modal, Select, Badge } from '@/components/ui';
import { CodeEditor, LANGUAGES, detectLanguage } from '@/components/CodeEditor';
import { minimap } from '@/components/editor/extras';
import { openReplace } from '@/components/editor/find';
import { EditorPalette, EditorCommand } from '@/components/editor/Palette';
import { cls } from '@/lib/format';

const PREFS = 'rx-editor';
interface Prefs {
  wrap: boolean;
  minimap: boolean;
  size: number;
}
function loadPrefs(): Prefs {
  const d = { wrap: false, minimap: true, size: 13.5 };
  try {
    return { ...d, ...JSON.parse(localStorage.getItem(PREFS) || '{}') };
  } catch {
    return d;
  }
}

interface Status {
  line: number;
  col: number;
  selected: number;
  cursors: number;
  lines: number;
}

export default function FileEditor() {
  const { id, can } = useServer();
  const [, navigate] = useLocation();
  const params = new URLSearchParams(useSearch());
  const path = normalize(params.get('file') || '/');
  const isNew = params.get('new') === '1';
  const startLine = Number(params.get('line')) || 0;
  const name = basename(path);
  useTitle(`Edit ${name}`);
  const [content, setContent] = useState<string | null>(isNew ? '' : null);
  const [lang, setLang] = useState(() => detectLanguage(name));
  const [error, setError] = useState<unknown>(null);
  const [saving, setSaving] = useState(false);
  const [dirty, setDirty] = useState(false);
  // The editor works with \n; a file that came with \r\n is written back that way.
  const [crlf, setCrlf] = useState(false);
  const [prefs, setPrefs] = useState(loadPrefs);
  const [full, setFull] = useState(false);
  const [palette, setPalette] = useState<string | null>(null);
  const [status, setStatus] = useState<Status>({ line: 1, col: 1, selected: 0, cursors: 1, lines: 1 });
  const [unit, setUnit] = useState('  ');
  const view = useRef<EditorView | null>(null);
  const saved = useRef<{ doc: Text; crlf: boolean } | null>(null);
  /** What the file on the server was when it was opened or last saved here. */
  const known = useRef<string | null>(null);
  /** Why it wasn't saved: it is another file by now. */
  const [conflict, setConflict] = useState<string | null>(null);
  const [opened, setOpened] = useState(0);
  const readOnly = !can(isNew ? 'file.create' : 'file.update');

  useEffect(() => {
    setLang(detectLanguage(name));
    setDirty(false);
    setError(null);
    setConflict(null);
    known.current = isNew ? 'none' : null;
    if (isNew) {
      setContent('');
      setCrlf(false);
      return;
    }
    let alive = true;
    setContent(null);
    api
      .contents(id, path, (hash) => alive && (known.current = hash))
      .then((c) => {
        if (!alive) return;
        const text = typeof c === 'string' ? c : JSON.stringify(c, null, 2);
        setCrlf(text.includes('\r\n'));
        setContent(text.replace(/\r\n?/g, '\n'));
      })
      .catch((e) => alive && setError(e));
    return () => {
      alive = false;
    };
  }, [id, path, isNew, opened]);

  useEffect(() => {
    if (!dirty) return;
    const h = (e: BeforeUnloadEvent) => {
      e.preventDefault();
    };
    window.addEventListener('beforeunload', h);
    return () => window.removeEventListener('beforeunload', h);
  }, [dirty]);

  useEffect(() => localStorage.setItem(PREFS, JSON.stringify(prefs)), [prefs]);
  const pref = (p: Partial<Prefs>) => setPrefs((x) => ({ ...x, ...p }));
  const zoom = (by: number) => setPrefs((x) => ({ ...x, size: Math.max(10, Math.min(24, x.size + by)) }));

  const onReady = (v: EditorView) => {
    view.current = v;
    saved.current = { doc: v.state.doc, crlf };
    setUnit(v.state.facet(indentUnit));
    if (matchMedia('(pointer: fine)').matches) v.focus();
    // A search result: right to its line.
    if (startLine > 1) requestAnimationFrame(() => goto(startLine, 1));
  };

  const setEol = (next: boolean) => {
    setCrlf(next);
    const v = view.current;
    if (v && saved.current) setDirty(next !== saved.current.crlf || !v.state.doc.eq(saved.current.doc));
  };

  const save = async (force?: boolean) => {
    const v = view.current;
    if (!v || saving) return;
    if (readOnly) return toast('You do not have permission to save this file.', 'danger');
    const doc = v.state.doc;
    const eol = crlf;
    const text = doc.toString();
    setSaving(true);
    try {
      known.current = await api.write(id, path, eol ? text.replace(/\n/g, '\r\n') : text, force ? null : known.current);
      setConflict(null);
      saved.current = { doc, crlf: eol };
      // Something may have been typed while the file was being saved.
      setDirty(!(view.current?.state.doc.eq(doc) ?? true));
      invalidate(`files:${id}:${dirname(path)}`);
      toast(`Saved ${name}.`);
      if (isNew) navigate(`/server/${id}/files/edit?file=${encodeURIComponent(path)}`, { replace: true });
    } catch (e) {
      if (e instanceof ApiError && e.errors[0]?.code === 'FileChangedException') setConflict(e.message);
      else toast.error(e);
    } finally {
      setSaving(false);
    }
  };

  const extra = useMemo(
    () => [
      prefs.wrap ? EditorView.lineWrapping : [],
      prefs.minimap ? minimap : [],
      EditorView.theme({ '&': { fontSize: `${prefs.size}px` } }),
      keymap.of([
        { key: 'F1', preventDefault: true, run: () => (setPalette(''), true) },
        { key: 'Mod-Shift-p', preventDefault: true, run: () => (setPalette(''), true) },
        { key: 'Ctrl-g', preventDefault: true, run: () => (setPalette(':'), true) },
        { key: 'Alt-z', preventDefault: true, run: () => (setPrefs((x) => ({ ...x, wrap: !x.wrap })), true) },
      ]),
      EditorView.updateListener.of((u) => {
        // Text.eq compares shared pieces, so this stays cheap in big files.
        if (u.docChanged && saved.current) setDirty(!u.state.doc.eq(saved.current.doc));
        if (u.docChanged || u.selectionSet) setStatus(readStatus(u.view));
      }),
    ],
    [prefs]
  );

  const withView = (fn: (v: EditorView) => unknown) => () => {
    const v = view.current;
    if (!v) return;
    v.focus();
    fn(v);
  };
  const commands: EditorCommand[] = [
    ...(readOnly ? [] : [{ label: 'Save', keys: 'Ctrl S', run: () => void save() }]),
    { label: 'Find', keys: 'Ctrl F', run: withView(openSearchPanel) },
    { label: 'Go to line', keys: 'Ctrl G', run: () => setTimeout(() => setPalette(':')) },
    ...(readOnly
      ? []
      : [
          { label: 'Replace', keys: 'Ctrl H', run: withView(openReplace) },
          ...(lang === 'json' ? [{ label: 'Format JSON', run: withView((v) => formatJson(v, unit)) }] : []),
          { label: 'Toggle comment', keys: 'Ctrl /', run: withView(toggleComment) },
          { label: 'Duplicate line', keys: 'Shift Alt ↓', run: withView(copyLineDown) },
          { label: 'Move line up', keys: 'Alt ↑', run: withView(moveLineUp) },
          { label: 'Move line down', keys: 'Alt ↓', run: withView(moveLineDown) },
          { label: 'Delete line', keys: 'Ctrl Shift K', run: withView(deleteLine) },
          { label: 'Undo', keys: 'Ctrl Z', run: withView(undo) },
          { label: 'Redo', keys: 'Ctrl Y', run: withView(redo) },
        ]),
    { label: 'Select all occurrences', keys: 'Ctrl Shift L', run: withView(selectSelectionMatches) },
    { label: 'Add cursor above', keys: 'Ctrl Alt ↑', run: withView(addCursorAbove) },
    { label: 'Add cursor below', keys: 'Ctrl Alt ↓', run: withView(addCursorBelow) },
    { label: 'Fold all', keys: 'Ctrl Alt [', run: withView(foldAll) },
    { label: 'Unfold all', keys: 'Ctrl Alt ]', run: withView(unfoldAll) },
    { label: prefs.wrap ? 'Turn off word wrap' : 'Turn on word wrap', keys: 'Alt Z', run: () => pref({ wrap: !prefs.wrap }) },
    { label: prefs.minimap ? 'Hide minimap' : 'Show minimap', run: () => pref({ minimap: !prefs.minimap }) },
    { label: 'Bigger text', run: () => zoom(1) },
    { label: 'Smaller text', run: () => zoom(-1) },
    { label: full ? 'Exit full screen' : 'Full screen', run: () => setFull(!full) },
  ];
  const closePalette = () => {
    setPalette(null);
    view.current?.focus();
  };
  const goto = (line: number, col: number) =>
    withView((v) => {
      const l = v.state.doc.line(Math.max(1, Math.min(line, v.state.doc.lines)));
      const pos = Math.min(l.to, l.from + Math.max(0, col - 1));
      v.dispatch({ selection: { anchor: pos }, effects: EditorView.scrollIntoView(pos, { y: 'center' }) });
    })();

  const back = `/server/${id}/files${dirname(path) === '/' ? '' : `?dir=${encodeURIComponent(dirname(path))}`}`;

  return (
    <div class={cls('editor-page', full && 'full')}>
      <div class="editor-head">
        <Link href={back} class="btn ghost sm icon" aria-label="Back to files" title="Back to files">
          <ChevronLeft />
        </Link>
        <h1 class="editor-path mono" title={path}>
          <span class="truncate faint">{dirname(path) === '/' ? '/' : `${dirname(path)}/`}</span>
          <span class="editor-name">{name}</span>
        </h1>
        {isNew ? <Badge kind="accent">New</Badge> : dirty ? <Badge kind="warn">Unsaved</Badge> : readOnly ? <Badge>Read only</Badge> : null}
        <div class="editor-tools">
          <Button size="sm" variant="ghost" icon aria-label="Find" title="Find (Ctrl+F)" onClick={withView(openSearchPanel)}>
            <Search />
          </Button>
          <Button size="sm" variant="ghost" icon aria-label="Word wrap" aria-pressed={prefs.wrap} title="Word wrap (Alt+Z)" onClick={() => pref({ wrap: !prefs.wrap })}>
            <WrapText />
          </Button>
          <Button size="sm" variant="ghost" icon class="hide-sm" aria-label="Minimap" aria-pressed={prefs.minimap} title="Minimap" onClick={() => pref({ minimap: !prefs.minimap })}>
            <MapIcon />
          </Button>
          <Button size="sm" variant="ghost" icon aria-label="Commands" title="Commands (F1)" onClick={() => setPalette('')}>
            <Command />
          </Button>
          <Button size="sm" variant="ghost" icon aria-label={full ? 'Exit full screen' : 'Full screen'} title={full ? 'Exit full screen' : 'Full screen'} onClick={() => setFull(!full)}>
            {full ? <Minimize2 /> : <Maximize2 />}
          </Button>
          <Button size="sm" variant="primary" onClick={() => save()} loading={saving} disabled={content === null || readOnly || (!dirty && !isNew)} title="Save (Ctrl+S)">
            <Save /> Save
          </Button>
        </div>
      </div>
      <ErrorBlock error={error} />
      {content === null && !error ? (
        <Loading label="Opening file" />
      ) : content !== null ? (
        <>
          <div class="editor-main">
            <CodeEditor key={`${path}:${opened}`} rich value={content} language={lang} extra={extra} onReady={onReady} onSave={() => save()} readOnly={readOnly} />
            {palette !== null ? <EditorPalette key={palette} initial={palette} commands={commands} lines={status.lines} onGoto={goto} onClose={closePalette} /> : null}
          </div>
          <div class="editor-status">
            <button type="button" onClick={() => setPalette(':')} title="Go to line (Ctrl+G)">
              Ln {status.line}, Col {status.col}
            </button>
            {status.cursors > 1 ? <span>{status.cursors} cursors</span> : status.selected ? <span>{status.selected} selected</span> : null}
            <span class="hide-sm">{status.lines} lines</span>
            <span class="editor-status-gap" />
            <span class="hide-sm">{unit === '\t' ? 'Tabs' : `Spaces: ${unit.length}`}</span>
            <button type="button" disabled={readOnly} onClick={() => setEol(!crlf)} title="Line endings: LF for Linux, CRLF for Windows">
              {crlf ? 'CRLF' : 'LF'}
            </button>
            <Select size="sm" aria-label="Language" value={lang} onValue={setLang} options={LANGUAGES} />
          </div>
        </>
      ) : null}
      <Modal
        open={conflict !== null}
        onClose={() => setConflict(null)}
        title="Not saved"
        footer={
          <>
            <Button onClick={() => setConflict(null)} data-autofocus>
              Keep editing
            </Button>
            {conflict?.includes('deleted') ? null : (
              <Button
                onClick={() => {
                  if (isNew) return navigate(`/server/${id}/files/edit?file=${encodeURIComponent(path)}`, { replace: true });
                  setOpened((n) => n + 1);
                }}
              >
                Open the one on the server
              </Button>
            )}
            <Button variant="danger" solid loading={saving} onClick={() => save(true)}>
              {conflict?.includes('deleted') ? 'Save it again' : 'Overwrite it'}
            </Button>
          </>
        }
      >
        <p>{conflict}</p>
        {conflict?.includes('deleted') ? null : <p class="small muted">Opening the one on the server drops what you changed here. Overwriting drops what was changed there.</p>}
      </Modal>
    </div>
  );
}

function readStatus(v: EditorView): Status {
  const { state } = v;
  const head = state.selection.main.head;
  const line = state.doc.lineAt(head);
  return {
    line: line.number,
    col: head - line.from + 1,
    selected: state.selection.ranges.reduce((n, r) => n + r.to - r.from, 0),
    cursors: state.selection.ranges.length,
    lines: state.doc.lines,
  };
}

function formatJson(v: EditorView, unit: string) {
  const text = v.state.doc.toString();
  try {
    const out = JSON.stringify(JSON.parse(text), null, unit) + (text.endsWith('\n') ? '\n' : '');
    if (out !== text) v.dispatch({ changes: { from: 0, to: text.length, insert: out } });
  } catch (e) {
    toast(`This isn't valid JSON: ${(e as Error).message}`, 'danger');
  }
}
