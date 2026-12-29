import { useEffect, useRef } from 'preact/hooks';
import { EditorState, Compartment, Extension, Prec } from '@codemirror/state';
import { EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection, highlightSpecialChars, rectangularSelection, crosshairCursor, dropCursor } from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { searchKeymap, highlightSelectionMatches } from '@codemirror/search';
import { findWidget } from './editor/find';
import { bracketColors, indentUnitOf, richEditing } from './editor/extras';
import { HighlightStyle, syntaxHighlighting, indentOnInput, bracketMatching, foldGutter, foldKeymap, StreamLanguage, StreamParser } from '@codemirror/language';
import { tags as t } from '@lezer/highlight';

export const LANGUAGES: { value: string; label: string }[] = [
  { value: 'plain', label: 'Plain text' },
  { value: 'json', label: 'JSON' },
  { value: 'yaml', label: 'YAML' },
  { value: 'properties', label: 'Properties / INI' },
  { value: 'toml', label: 'TOML' },
  { value: 'shell', label: 'Shell' },
  { value: 'javascript', label: 'JavaScript' },
  { value: 'typescript', label: 'TypeScript' },
  { value: 'xml', label: 'XML' },
  { value: 'html', label: 'HTML' },
  { value: 'css', label: 'CSS' },
  { value: 'python', label: 'Python' },
  { value: 'lua', label: 'Lua' },
  { value: 'markdown', label: 'Markdown' },
  { value: 'dockerfile', label: 'Dockerfile' },
];

export function detectLanguage(filename: string): string {
  const n = filename.toLowerCase();
  const ext = n.includes('.') ? n.slice(n.lastIndexOf('.') + 1) : '';
  if (n === 'dockerfile' || n.endsWith('.dockerfile')) return 'dockerfile';
  switch (ext) {
    case 'json':
    case 'json5':
    case 'mcmeta':
      return 'json';
    case 'yml':
    case 'yaml':
      return 'yaml';
    case 'properties':
    case 'ini':
    case 'cfg':
    case 'conf':
    case 'env':
    case 'lang':
      return 'properties';
    case 'toml':
      return 'toml';
    case 'sh':
    case 'bash':
    case 'zsh':
      return 'shell';
    case 'js':
    case 'mjs':
    case 'cjs':
      return 'javascript';
    case 'ts':
      return 'typescript';
    case 'xml':
      return 'xml';
    case 'html':
    case 'htm':
      return 'html';
    case 'css':
      return 'css';
    case 'py':
      return 'python';
    case 'lua':
      return 'lua';
    case 'md':
      return 'markdown';
    default:
      return n.startsWith('.env') ? 'properties' : 'plain';
  }
}

const legacy = (p: Promise<StreamParser<unknown>>) => p.then((parser) => StreamLanguage.define(parser));

async function loadLanguage(lang: string): Promise<Extension> {
  switch (lang) {
    case 'json':
      return import('./editor/json').then((m) => m.jsonWithErrors());
    case 'yaml':
      return (await import('@codemirror/lang-yaml')).yaml();
    case 'javascript':
      return (await import('@codemirror/lang-javascript')).javascript();
    case 'typescript':
      return (await import('@codemirror/lang-javascript')).javascript({ typescript: true });
    case 'xml':
      return (await import('@codemirror/lang-xml')).xml();
    case 'html':
      return (await import('@codemirror/lang-html')).html();
    case 'css':
      return (await import('@codemirror/lang-css')).css();
    case 'python':
      return (await import('@codemirror/lang-python')).python();
    case 'markdown':
      return (await import('@codemirror/lang-markdown')).markdown();
    case 'shell':
      return legacy(import('@codemirror/legacy-modes/mode/shell').then((m) => m.shell as StreamParser<unknown>));
    case 'properties':
      return legacy(import('@codemirror/legacy-modes/mode/properties').then((m) => m.properties as StreamParser<unknown>));
    case 'toml':
      return legacy(import('@codemirror/legacy-modes/mode/toml').then((m) => m.toml as StreamParser<unknown>));
    case 'lua':
      return legacy(import('@codemirror/legacy-modes/mode/lua').then((m) => m.lua as StreamParser<unknown>));
    case 'dockerfile':
      return legacy(import('@codemirror/legacy-modes/mode/dockerfile').then((m) => m.dockerFile as StreamParser<unknown>));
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
  { tag: [t.function(t.variableName), t.function(t.propertyName)], color: 'var(--syn-function)' },
  { tag: [t.typeName, t.className, t.tagName], color: 'var(--syn-type)' },
  { tag: [t.heading], color: 'var(--syn-keyword)', fontWeight: '600' },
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
    loadLanguage(language).then((ext) => alive && view.current?.dispatch({ effects: langComp.current.reconfigure(ext) }));
    return () => {
      alive = false;
    };
  }, [language]);

  useEffect(() => {
    view.current?.dispatch({ effects: roComp.current.reconfigure(EditorState.readOnly.of(!!readOnly)) });
  }, [readOnly]);

  useEffect(() => {
    view.current?.dispatch({ effects: extraComp.current.reconfigure(extra || []) });
  }, [extra]);

  return <div class={`code-editor ${c || ''}`} ref={host} style={minHeight ? { minHeight: `${minHeight}px` } : undefined} />;
}

export default CodeEditor;
