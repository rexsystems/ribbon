import { EditorState, Extension, Prec, RangeSetBuilder } from '@codemirror/state';
import { Decoration, DecorationSet, EditorView, keymap, ViewPlugin, ViewUpdate } from '@codemirror/view';
import { indentUnit, language, syntaxTree } from '@codemirror/language';
import { autocompletion, closeBrackets, closeBracketsKeymap, completeAnyWord, completionKeymap } from '@codemirror/autocomplete';
import { indentationMarkers } from '@replit/codemirror-indentation-markers';
import { showMinimap } from '@replit/codemirror-minimap';

// ---------- indentation ----------
/** The indentation a file already uses: a tab, or the most common step in spaces. */
export function detectIndent(text: string): string {
  const steps = new Map<number, number>();
  let tabs = 0;
  let prev = 0;
  for (const line of text.slice(0, 60_000).split('\n')) {
    if (!line.trim()) continue;
    if (line[0] === '\t') {
      tabs++;
      continue;
    }
    const n = line.length - line.trimStart().length;
    const d = Math.abs(n - prev);
    if (d >= 2 && d <= 8) steps.set(d, (steps.get(d) || 0) + 1);
    prev = n;
  }
  const [best] = [...steps].sort((a, b) => b[1] - a[1]);
  if (tabs > (best?.[1] ?? 0)) return '\t';
  return ' '.repeat(best?.[0] ?? 2);
}

export function indentUnitOf(text: string): Extension {
  const unit = detectIndent(text);
  return [indentUnit.of(unit), EditorState.tabSize.of(unit === '\t' ? 4 : unit.length)];
}

// ---------- colored bracket pairs ----------
const OPEN = new Set(['(', '[', '{']);
const CLOSE = new Set([')', ']', '}']);
const LEVELS = [0, 1, 2].map((n) => Decoration.mark({ class: `cm-bracket-${n}` }));

function colorBrackets(view: EditorView): DecorationSet {
  const b = new RangeSetBuilder<Decoration>();
  const tree = syntaxTree(view.state);
  for (const { from, to } of view.visibleRanges) {
    tree.iterate({
      from,
      to,
      enter(node) {
        if (node.to - node.from !== 1 || !(OPEN.has(node.name) || CLOSE.has(node.name))) return;
        // Nesting depth: how many enclosing nodes are bracketed themselves.
        let depth = 0;
        for (let p = node.node.parent?.parent; p; p = p.parent) if (p.firstChild && OPEN.has(p.firstChild.name)) depth++;
        b.add(node.from, node.to, LEVELS[depth % 3]);
      },
    });
  }
  return b.finish();
}

export const bracketColors = Prec.high(
  ViewPlugin.fromClass(
    class {
      decorations: DecorationSet;
      constructor(view: EditorView) {
        this.decorations = colorBrackets(view);
      }
      update(u: ViewUpdate) {
        if (u.docChanged || u.viewportChanged || syntaxTree(u.startState) !== syntaxTree(u.state)) this.decorations = colorBrackets(u.view);
      }
    },
    { decorations: (v) => v.decorations }
  )
);

// ---------- full-page editor ----------
export const richEditing: Extension = [
  closeBrackets(),
  autocompletion({ icons: true, maxRenderedOptions: 40 }),
  // Words already in the file, next to what the language suggests.
  EditorState.languageData.of(() => [{ autocomplete: completeAnyWord }]),
  indentationMarkers({
    highlightActiveBlock: true,
    hideFirstIndent: false,
    colors: { light: 'var(--border)', dark: 'var(--border)', activeLight: 'var(--text-3)', activeDark: 'var(--text-3)' },
  }),
  keymap.of([...closeBracketsKeymap, ...completionKeymap]),
];

const MINIMAP_MAX_LINES = 20_000;
// The language comes after the text; naming it here has the minimap colored when it does.
export const minimap: Extension = showMinimap.compute(['doc', language], (state) =>
  state.doc.lines > MINIMAP_MAX_LINES ? null : { create: () => ({ dom: document.createElement('div') }), displayText: 'blocks', showOverlay: 'always' }
);
