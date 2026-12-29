import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'preact/hooks';
import { cls } from '@/lib/format';

export interface EditorCommand {
  label: string;
  keys?: string;
  run: () => void;
}

/** F1 inside the editor: run a command by name, or type `:120` to jump to a line. */
export function EditorPalette({ commands, initial, lines, onGoto, onClose }: { commands: EditorCommand[]; initial: string; lines: number; onGoto: (line: number, col: number) => void; onClose: () => void }) {
  const [q, setQ] = useState(initial);
  const [active, setActive] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const goto = q.startsWith(':');
  const shown = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    return goto ? [] : commands.filter((c) => words.every((w) => c.label.toLowerCase().includes(w)));
  }, [q, commands]);

  // Before the paint, so the next key already lands here and not in the file.
  useLayoutEffect(() => {
    input.current?.focus();
    input.current?.setSelectionRange(q.length, q.length);
  }, []);
  useEffect(() => {
    list.current?.querySelector('.active')?.scrollIntoView({ block: 'nearest' });
  }, [active]);

  const run = (c?: EditorCommand) => {
    if (!c) return;
    onClose();
    c.run();
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const step = e.key === 'ArrowDown' ? 1 : e.key === 'ArrowUp' ? -1 : 0;
    if (step && shown.length) setActive((a) => (a + step + shown.length) % shown.length);
    else if (e.key === 'Escape') onClose();
    else if (e.key === 'Enter') {
      if (!goto) run(shown[active]);
      else {
        const [line, col] = q.slice(1).split(/[:,]/).map((x) => parseInt(x, 10));
        onClose();
        if (line) onGoto(line, col || 1);
      }
    } else return;
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <div class="editor-palette" role="dialog" aria-label="Editor commands">
      <input
        ref={input}
        class="input"
        value={q}
        placeholder="Type a command, or :line"
        aria-label="Editor command"
        autoComplete="off"
        spellcheck={false}
        onInput={(e) => (setQ((e.target as HTMLInputElement).value), setActive(0))}
        onKeyDown={onKeyDown}
        onBlur={onClose}
      />
      <div class="editor-palette-list" ref={list} onMouseDown={(e) => e.preventDefault()}>
        {goto ? (
          <div class="editor-palette-note">Go to line 1 to {lines}</div>
        ) : shown.length ? (
          shown.map((c, i) => (
            <button type="button" tabIndex={-1} key={c.label} class={cls(i === active && 'active')} onMouseMove={() => i !== active && setActive(i)} onClick={() => run(c)}>
              <span class="truncate">{c.label}</span>
              {c.keys ? <span class="keys">{c.keys}</span> : null}
            </button>
          ))
        ) : (
          <div class="editor-palette-note">No matching command</div>
        )}
      </div>
    </div>
  );
}
