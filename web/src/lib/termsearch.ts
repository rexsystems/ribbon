import type { IBufferLine, Terminal } from '@xterm/xterm';

// Search and download for the console. What is found is shown as the terminal's own
// selection, which moves along when old lines fall out at the top.

interface Match {
  row: number;
  col: number;
  /** in cells */
  length: number;
}

/** Lines as they were printed: rows that only wrap belong together. */
function* printed(term: Terminal): Generator<{ row: number; rows: IBufferLine[] }> {
  const buf = term.buffer.active;
  for (let y = 0; y < buf.length; ) {
    const rows = [buf.getLine(y)!];
    const row = y++;
    for (let l = buf.getLine(y); y < buf.length && l?.isWrapped; l = buf.getLine(y)) {
      rows.push(l);
      y++;
    }
    yield { row, rows };
  }
}

const text = (rows: IBufferLine[]) => rows.map((r, i) => r.translateToString(i === rows.length - 1)).join('');

/** The cell in which each character of the text starts: some take two. */
function cells(rows: IBufferLine[], cols: number): number[] {
  const out: number[] = [];
  rows.forEach((r, i) => {
    for (let x = 0; x < r.length; x++) {
      const c = r.getCell(x);
      if (!c || c.getWidth() === 0) continue;
      for (let k = 0; k < Math.max(1, c.getChars().length); k++) out.push(i * cols + x);
    }
  });
  return out;
}

export function findAll(term: Terminal, query: string): Match[] {
  if (!query) return [];
  const re = new RegExp(query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'), 'gi');
  const out: Match[] = [];
  for (const { row, rows } of printed(term)) {
    const found = [...text(rows).matchAll(re)];
    if (!found.length) continue;
    const at = cells(rows, term.cols);
    for (const m of found) {
      const from = at[m.index] ?? 0;
      const to = at[m.index + m[0].length] ?? from + m[0].length;
      out.push({ row: row + Math.floor(from / term.cols), col: from % term.cols, length: Math.max(1, to - from) });
    }
  }
  return out;
}

const order = (a: { row: number; col: number }, b: { row: number; col: number }) => a.row - b.row || a.col - b.col;

/** Shows the match before (or after) the one shown now; the newest one first. */
export function show(term: Terminal, query: string, step: 'first' | 'older' | 'newer'): { at: number; of: number } {
  const all = findAll(term, query);
  if (!all.length) {
    term.clearSelection();
    return { at: 0, of: 0 };
  }
  const sel = step === 'first' ? undefined : term.getSelectionPosition();
  const now = sel && { row: sel.start.y, col: sel.start.x };
  let i = all.length - 1;
  if (now && step === 'older') {
    while (i >= 0 && order(all[i], now) >= 0) i--;
    if (i < 0) i = all.length - 1;
  } else if (now) {
    i = all.findIndex((m) => order(m, now) > 0);
    if (i < 0) i = 0;
  }
  const m = all[i];
  term.select(m.col, m.row, m.length);
  term.scrollToLine(Math.max(0, m.row - Math.floor(term.rows / 2)));
  return { at: i + 1, of: all.length };
}

export function consoleText(term: Terminal): string {
  const lines = [...printed(term)].map((l) => text(l.rows));
  while (lines.length && !lines[lines.length - 1].trim()) lines.pop();
  return lines.length ? lines.join('\n') + '\n' : '';
}

export function saveText(name: string, content: string) {
  const url = URL.createObjectURL(new Blob([content], { type: 'text/plain;charset=utf-8' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
}
