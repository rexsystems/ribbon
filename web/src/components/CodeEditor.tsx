import { useEffect, useRef } from 'preact/hooks';
import { EditorState, Compartment, Extension, Prec } from '@codemirror/state';
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, highlightSpecialChars, rectangularSelection, crosshairCursor, dropCursor } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { searchKeymap, highlightSelectionMatches } from '@codemirror/search';
import { look } from '@/lib/look';
import { theme as panelTheme } from '@/lib/store';
import { toast } from '@/lib/toast';
import { keepComments } from './editor/comments';
import { findWidget } from './editor/find';
import { bracketColors, indentUnitOf, richEditing } from './editor/extras';
import { HighlightStyle, syntaxHighlighting, indentOnInput, bracketMatching, foldGutter, foldKeymap, StreamLanguage, StreamParser } from '@codemirror/language';
import { tags as t } from '@lezer/highlight';

export const LANGUAGES: { value: string; label: string }[] = [
  { value: 'plain', label: 'Plain text' },
  { value: 'json', label: 'JSON' },
  { value: 'json5', label: 'JSON5' },
  { value: 'yaml', label: 'YAML' },
  { value: 'properties', label: 'Properties / INI' },
  { value: 'toml', label: 'TOML' },
  { value: 'log', label: 'Log' },
  { value: 'shell', label: 'Shell' },
  { value: 'powershell', label: 'PowerShell' },
  { value: 'javascript', label: 'JavaScript' },
  { value: 'typescript', label: 'TypeScript' },
  { value: 'xml', label: 'XML' },
  { value: 'html', label: 'HTML' },
  { value: 'css', label: 'CSS' },
  { value: 'python', label: 'Python' },
  { value: 'lua', label: 'Lua' },
  { value: 'skript', label: 'Skript' },
  { value: 'java', label: 'Java' },
  { value: 'kotlin', label: 'Kotlin' },
  { value: 'groovy', label: 'Groovy' },
  { value: 'csharp', label: 'C#' },
  { value: 'cpp', label: 'C / C++' },
  { value: 'go', label: 'Go' },
  { value: 'rust', label: 'Rust' },
  { value: 'ruby', label: 'Ruby' },
  { value: 'sql', label: 'SQL' },
  { value: 'markdown', label: 'Markdown' },
  { value: 'dockerfile', label: 'Dockerfile' },
  { value: 'nginx', label: 'Nginx' },
];

const EXTENSIONS: Record<string, string> = Object.fromEntries(
  Object.entries({
    json: 'json mcmeta webmanifest',
    json5: 'json5 jsonc',
    yaml: 'yml yaml',
    properties: 'properties ini cfg conf env lang vdf service',
    toml: 'toml',
    log: 'log',
    shell: 'sh bash zsh',
    powershell: 'ps1 psm1',
    javascript: 'js mjs cjs jsx',
    typescript: 'ts mts cts tsx',
    xml: 'xml svg',
    html: 'html htm',
    css: 'css',
    python: 'py',
    lua: 'lua',
    skript: 'sk',
    java: 'java',
    kotlin: 'kt kts',
    groovy: 'groovy gradle',
    csharp: 'cs',
    cpp: 'c h cc cpp hpp',
    go: 'go',
    rust: 'rs',
    ruby: 'rb',
    sql: 'sql',
    markdown: 'md',
    dockerfile: 'dockerfile',
    nginx: 'nginx',
  }).flatMap(([lang, exts]) => exts.split(' ').map((ext) => [ext, lang]))
);
const NAMES: Record<string, string> = {
  dockerfile: 'dockerfile',
  'eula.txt': 'properties',
  'nginx.conf': 'nginx',
  '.bashrc': 'shell',
  '.profile': 'shell',
};

export function detectLanguage(filename: string): string {
  // config.yml.old is still YAML.
  const n = filename.toLowerCase().replace(/(.)\.(old|bak|backup|example|sample|dist|default|disabled|orig)$/, '$1');
  const ext = n.includes('.') ? n.slice(n.lastIndexOf('.') + 1) : '';
  const known = (map: Record<string, string>, key: string) => (Object.hasOwn(map, key) ? map[key] : undefined);
  return known(NAMES, n) || known(EXTENSIONS, ext) || (n.startsWith('.env') ? 'properties' : 'plain');
}

const legacy = (p: Promise<unknown>) => p.then((parser) => StreamLanguage.define(parser as StreamParser<unknown>));

async function loadLanguage(lang: string): Promise<Extension> {
  switch (lang) {
    case 'json':
      return import('./editor/json').then((m) => m.jsonWithErrors());
    case 'json5':
      return legacy(
        import('@codemirror/legacy-modes/mode/javascript').then((m) => {
          const json5 = m.json as StreamParser<unknown>;
          return {
            ...json5,
            token(stream, state) {
              const token = json5.token(stream, state);
              return token === 'string property' ? 'property' : token;
            },
          } satisfies StreamParser<unknown>;
        })
      );
    case 'yaml':
      return [
        keepComments((await import('@codemirror/lang-yaml')).yaml(), /^#/),
        // Most values in a config have no quotes and the parser only calls them content.
        // Without a scope: the minimap doesn't look at styles that have one.
        syntaxHighlighting(HighlightStyle.define([{ tag: t.content, color: 'var(--syn-string)' }])),
      ];
    case 'javascript':
      return keepComments((await import('@codemirror/lang-javascript')).javascript({ jsx: true }), /^\/[/*]/);
    case 'typescript':
      return keepComments((await import('@codemirror/lang-javascript')).javascript({ typescript: true }), /^\/[/*]/);
    case 'xml':
      return (await import('@codemirror/lang-xml')).xml();
    case 'html':
      return (await import('@codemirror/lang-html')).html();
    case 'css':
      return keepComments((await import('@codemirror/lang-css')).css(), /^\/\*/);
    case 'python':
      return keepComments((await import('@codemirror/lang-python')).python(), /^#/);
    case 'markdown':
      return (await import('@codemirror/lang-markdown')).markdown();
    case 'properties':
      return legacy(import('./editor/plainModes').then((m) => m.config));
    case 'log':
      return legacy(import('./editor/plainModes').then((m) => m.log));
    case 'skript':
      return legacy(import('./editor/plainModes').then((m) => m.skript));
    case 'shell':
      return legacy(import('@codemirror/legacy-modes/mode/shell').then((m) => m.shell));
    case 'powershell':
      return legacy(import('@codemirror/legacy-modes/mode/powershell').then((m) => m.powerShell));
    case 'toml':
      return legacy(import('@codemirror/legacy-modes/mode/toml').then((m) => m.toml));
    case 'lua':
      return legacy(import('@codemirror/legacy-modes/mode/lua').then((m) => m.lua));
    case 'dockerfile':
      return legacy(import('@codemirror/legacy-modes/mode/dockerfile').then((m) => m.dockerFile));
    case 'nginx':
      return legacy(import('@codemirror/legacy-modes/mode/nginx').then((m) => m.nginx));
    case 'java':
    case 'kotlin':
    case 'csharp':
    case 'cpp':
      return legacy(import('@codemirror/legacy-modes/mode/clike').then((m) => (m as unknown as Record<string, unknown>)[lang]));
    case 'groovy':
      return legacy(import('@codemirror/legacy-modes/mode/groovy').then((m) => m.groovy));
    case 'go':
      return legacy(import('@codemirror/legacy-modes/mode/go').then((m) => m.go));
    case 'rust':
      return legacy(import('@codemirror/legacy-modes/mode/rust').then((m) => m.rust));
    case 'ruby':
      return legacy(import('@codemirror/legacy-modes/mode/ruby').then((m) => m.ruby));
    case 'sql':
      return legacy(import('@codemirror/legacy-modes/mode/sql').then((m) => m.standardSQL));
    default:
      return [];
  }
}

// Colors come from CSS variables so the editor follows the light/dark theme without reconfiguring.
const theme = EditorView.theme({
  '&': { color: 'var(--text)', backgroundColor: 'var(--bg)', fontSize: '13.5px', height: '100%' },
  '.cm-scroller': { fontFamily: 'var(--mono)', lineHeight: '1.55' },
  '.cm-content': { caretColor: 'var(--accent)', padding: '8px 0' },
  '.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--accent)' },
  '&.cm-focused': { outline: 'none' },
  '.cm-cursor': { borderLeftWidth: '2px', marginLeft: '-1px', transition: 'left 70ms ease-out, top 70ms ease-out' },
  '.cm-lineNumbers .cm-gutterElement': { padding: '0 10px 0 14px', minWidth: '34px' },
  '.cm-foldGutter .cm-gutterElement': { padding: '0 6px 0 0', opacity: '0', transition: 'opacity 140ms' },
  '.cm-gutters:hover .cm-foldGutter .cm-gutterElement': { opacity: '1' },
  '&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection': { backgroundColor: 'var(--accent-soft) !important' },
  '.cm-activeLine': { backgroundColor: 'color-mix(in srgb, var(--surface-2) 70%, transparent)' },
  '.cm-gutters': { backgroundColor: 'var(--bg)', color: 'var(--text-3)', border: 'none' },
  '.cm-activeLineGutter': { backgroundColor: 'transparent', color: 'var(--accent)' },
  '.cm-foldPlaceholder': { backgroundColor: 'var(--surface-3)', border: 'none', color: 'var(--text-2)' },
  '.cm-selectionMatch': { backgroundColor: 'var(--accent-soft)' },
  '.cm-matchingBracket': { backgroundColor: 'var(--surface-3)', outline: '1px solid var(--border-strong)' },
  '.cm-panels': { backgroundColor: 'var(--surface-2)', color: 'var(--text)', borderColor: 'var(--border)' },
  '.cm-panels input, .cm-panels button': { fontFamily: 'var(--font)', fontSize: '13px' },
  '.cm-searchMatch': { backgroundColor: 'var(--warn-soft)', outline: '1px solid color-mix(in srgb, var(--warn) 45%, transparent)', borderRadius: '2px' },
  '.cm-searchMatch-selected': { backgroundColor: 'color-mix(in srgb, var(--accent) 40%, transparent)', outlineColor: 'var(--accent)' },
  '.cm-tooltip': { backgroundColor: 'var(--surface-2)', border: '1px solid var(--border-strong)', borderRadius: '8px', boxShadow: 'var(--shadow)', overflow: 'hidden' },
  '.cm-tooltip.cm-tooltip-autocomplete > ul': { fontFamily: 'var(--mono)', fontSize: '13px', padding: '4px', maxHeight: '240px' },
  '.cm-tooltip.cm-tooltip-autocomplete > ul > li': { padding: '4px 8px', borderRadius: '5px' },
  '.cm-tooltip.cm-tooltip-autocomplete > ul > li[aria-selected]': { backgroundColor: 'var(--surface-3)', color: 'var(--text)' },
  '.cm-completionMatchedText': { textDecoration: 'none', color: 'var(--accent)', fontWeight: '600' },
  '.cm-completionIcon': { opacity: '0.5' },
  '.cm-diagnostic': { padding: '7px 11px', fontFamily: 'var(--font)', fontSize: '13px' },
  '.cm-diagnostic-error': { borderLeft: '3px solid var(--danger)' },
});

const highlight = HighlightStyle.define([
  { tag: [t.keyword, t.operatorKeyword, t.modifier, t.controlKeyword], color: 'var(--syn-keyword)' },
  { tag: [t.string, t.special(t.string), t.regexp], color: 'var(--syn-string)' },
  { tag: [t.number, t.bool, t.null, t.atom], color: 'var(--syn-number)' },
  { tag: [t.comment, t.lineComment, t.blockComment, t.meta], color: 'var(--syn-comment)', fontStyle: 'italic' },
  { tag: [t.propertyName, t.attributeName, t.definition(t.propertyName)], color: 'var(--syn-property)' },
  { tag: [t.variableName, t.definition(t.variableName)], color: 'var(--text)' },
  { tag: [t.function(t.variableName), t.function(t.propertyName), t.standard(t.variableName), t.labelName, t.url], color: 'var(--syn-function)' },
  { tag: [t.typeName, t.className, t.tagName], color: 'var(--syn-type)' },
  { tag: [t.heading], color: 'var(--syn-keyword)', fontWeight: '600' },
  { tag: t.strong, fontWeight: '600' },
  { tag: t.emphasis, fontStyle: 'italic' },
  { tag: [t.punctuation, t.bracket, t.separator], color: 'var(--text-2)' },
  { tag: t.invalid, color: 'var(--danger)' },
]);

export interface CodeEditorProps {
  value: string;
  language?: string;
  onChange?: (v: string) => void;
  onSave?: () => void;
  readOnly?: boolean;
  class?: string;
  minHeight?: number;
  /** Minimap, suggestions and the rest of the full-page editor. */
  rich?: boolean;
  /** Extensions that may change while the editor is open. */
  extra?: Extension;
  /** The view, once created: lets the page read the text without copying it on every key. */
  onReady?: (view: EditorView) => void;
}

export function CodeEditor({ value, language = 'plain', onChange, onSave, readOnly, class: c, minHeight, rich, extra, onReady }: CodeEditorProps) {
  const host = useRef<HTMLDivElement>(null);
  const view = useRef<EditorView | null>(null);
  const langComp = useRef(new Compartment());
  const roComp = useRef(new Compartment());
  const extraComp = useRef(new Compartment());
  const cb = useRef({ onChange, onSave });
  cb.current = { onChange, onSave };

  useEffect(() => {
    const v = new EditorView({
      parent: host.current!,
      state: EditorState.create({
        doc: value,
        extensions: [
          lineNumbers(),
          highlightActiveLineGutter(),
          highlightSpecialChars(),
          history(),
          foldGutter(),
          drawSelection(),
          dropCursor(),
          EditorState.allowMultipleSelections.of(true),
          indentOnInput(),
          bracketMatching(),
          rectangularSelection(),
          crosshairCursor(),
          highlightActiveLine(),
          highlightSelectionMatches(),
          indentUnitOf(value),
          bracketColors,
          findWidget,
          rich ? richEditing : [],
          extraComp.current.of(extra || []),
          Prec.high(keymap.of([{ key: 'Mod-s', preventDefault: true, run: () => (cb.current.onSave?.(), true) }])),
          keymap.of([
            indentWithTab,
            ...defaultKeymap,
            ...searchKeymap,
            ...historyKeymap,
            ...foldKeymap,
          ]),
          theme,
          syntaxHighlighting(highlight),
          langComp.current.of([]),
          roComp.current.of(EditorState.readOnly.of(!!readOnly)),
          EditorView.updateListener.of((u) => {
            if (u.docChanged && cb.current.onChange) cb.current.onChange(u.state.doc.toString());
          }),
        ],
      }),
    });
    view.current = v;
    onReady?.(v);
    return () => v.destroy();
  }, []);

  // external value changes (e.g. file loaded)
  useEffect(() => {
    const v = view.current;
    if (v && v.state.doc.toString() !== value) v.dispatch({ changes: { from: 0, to: v.state.doc.length, insert: value } });
  }, [value]);

  useEffect(() => {
    let alive = true;
    loadLanguage(language).then(
      (ext) => alive && view.current?.dispatch({ effects: langComp.current.reconfigure(ext) }),
      // The panel was updated since this page was opened, or the connection dropped.
      () => alive && toast('The colors for this file could not be loaded. Save your changes and reload the page.', 'danger', 8000)
    );
    return () => {
      alive = false;
    };
  }, [language]);

  // The minimap is a drawing: it takes the new colors when the editor updates.
  useEffect(() => {
    const frame = requestAnimationFrame(() => view.current?.dispatch({}));
    return () => cancelAnimationFrame(frame);
  }, [panelTheme.value, look.value]);

  useEffect(() => {
    view.current?.dispatch({ effects: roComp.current.reconfigure(EditorState.readOnly.of(!!readOnly)) });
  }, [readOnly]);

  useEffect(() => {
    view.current?.dispatch({ effects: extraComp.current.reconfigure(extra || []) });
  }, [extra]);

  return <div class={`code-editor ${c || ''}`} ref={host} style={minHeight ? { minHeight: `${minHeight}px` } : undefined} />;
}

export default CodeEditor;
