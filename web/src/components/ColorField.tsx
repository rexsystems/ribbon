import { useEffect, useLayoutEffect, useRef, useState } from 'preact/hooks';
import { isColor, rgbOf } from '@/lib/look';
import { useClickOutside } from '@/lib/hooks';

type Hsv = [h: number, s: number, v: number];

function toHsv(hex: string): Hsv {
  const [r, g, b] = rgbOf(hex).map((x) => x / 255);
  const max = Math.max(r, g, b);
  const d = max - Math.min(r, g, b);
  const h = !d ? 0 : max === r ? ((g - b) / d) % 6 : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
  return [(h * 60 + 360) % 360, max ? d / max : 0, max];
}
function toHex([h, s, v]: Hsv): string {
  const f = (n: number) => {
    const k = (n + h / 60) % 6;
    return Math.round(255 * (v - v * s * Math.max(0, Math.min(k, 4 - k, 1))))
      .toString(16)
      .padStart(2, '0');
  };
  return `#${f(5)}${f(3)}${f(1)}`;
}

const clamp = (n: number) => Math.min(1, Math.max(0, n));

/** Drag anywhere on the element: reports the position inside it, 0 to 1 on both axes. */
function drag(onMove: (x: number, y: number) => void) {
  return (e: PointerEvent) => {
    const el = e.currentTarget as HTMLElement;
    el.setPointerCapture(e.pointerId);
    const at = (ev: PointerEvent) => {
      const r = el.getBoundingClientRect();
      onMove(clamp((ev.clientX - r.left) / r.width), clamp((ev.clientY - r.top) / r.height));
    };
    at(e);
    const up = () => {
      el.removeEventListener('pointermove', at);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
    };
    el.addEventListener('pointermove', at);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
  };
}

export function ColorField({ label, value, onValue, swatches = [] }: { label: string; value: string; onValue: (hex: string) => void; swatches?: string[] }) {
  const [open, setOpen] = useState(false);
  const [text, setText] = useState(value);
  // Kept apart from the hex so the hue survives going through grey and black.
  const [hsv, setHsv] = useState<Hsv>(() => toHsv(value));
  const wrap = useRef<HTMLDivElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  useClickOutside(wrap, () => setOpen(false), open);
  useEffect(() => {
    setText(value);
    if (toHex(hsv) !== value) setHsv(toHsv(value));
  }, [value]);
  useLayoutEffect(() => {
    const p = pop.current;
    const w = wrap.current;
    if (!open || !p || !w) return;
    p.showPopover?.();
    const place = () => {
      const r = w.getBoundingClientRect();
      const up = innerHeight - r.bottom < p.offsetHeight + 14 && r.top > p.offsetHeight + 14;
      p.style.left = `${Math.max(8, Math.min(r.left, innerWidth - p.offsetWidth - 8))}px`;
      p.style.top = `${up ? r.top - p.offsetHeight - 6 : r.bottom + 6}px`;
    };
    place();
    addEventListener('resize', place);
    document.addEventListener('scroll', place, true);
    return () => {
      removeEventListener('resize', place);
      document.removeEventListener('scroll', place, true);
    };
  }, [open]);

  const pick = (next: Hsv) => {
    setHsv(next);
    onValue(toHex(next));
  };
  const nudge = (e: KeyboardEvent) => {
    const by = e.shiftKey ? 0.1 : 0.02;
    const [h, s, v] = hsv;
    const to: Record<string, Hsv> = { ArrowLeft: [h, clamp(s - by), v], ArrowRight: [h, clamp(s + by), v], ArrowUp: [h, s, clamp(v + by)], ArrowDown: [h, s, clamp(v - by)] };
    if (!to[e.key]) return;
    e.preventDefault();
    pick(to[e.key]);
  };

  return (
    <div class="field color-field" ref={wrap}>
      <span class="label">{label}</span>
      <div class="color-row">
        <button type="button" class="color-swatch" style={{ background: value }} aria-label={`${label}: ${value}. Open the color picker`} aria-expanded={open} onClick={() => setOpen(!open)} />
        <input
          class="input mono"
          value={text}
          maxLength={7}
          spellcheck={false}
          aria-label={`${label} as hex`}
          onInput={(e) => {
            const t = (e.target as HTMLInputElement).value.trim();
            const hex = t.startsWith('#') ? t : `#${t}`;
            setText(t);
            if (isColor(hex)) onValue(hex.toLowerCase());
          }}
          onBlur={() => setText(value)}
        />
      </div>
      {open ? (
        <div class="color-pop" ref={pop} popover="manual">
          <div class="color-area" role="slider" tabIndex={0} aria-label="Saturation and brightness" aria-valuetext={value} style={{ '--hue': `hsl(${hsv[0]} 100% 50%)` } as any} onPointerDown={drag((x, y) => pick([hsv[0], x, 1 - y]))} onKeyDown={nudge}>
            <span style={{ left: `${hsv[1] * 100}%`, top: `${(1 - hsv[2]) * 100}%`, background: value }} />
          </div>
          <input class="range hue-range" type="range" min={0} max={360} value={hsv[0]} aria-label="Hue" onInput={(e) => pick([Number((e.target as HTMLInputElement).value), hsv[1], hsv[2]])} />
          {swatches.length ? (
            <div class="color-swatches">
              {swatches.map((s) => (
                <button type="button" key={s} class="color-swatch" style={{ background: s }} aria-label={s} onClick={() => onValue(s)} />
              ))}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

export function Slider({ label, value, min, max, step = 1, unit = '', onValue, class: c, disabled }: { label: string; value: number; min: number; max: number; step?: number; unit?: string; onValue: (n: number) => void; class?: string; disabled?: boolean }) {
  return (
    <label class="field slider-field">
      <span class="spread">
        <span class="label">{label}</span>
        <span class="faint small tabular">
          {value}
          {unit}
        </span>
      </span>
      <input class={`range ${c || ''}`} type="range" min={min} max={max} step={step} value={value} disabled={disabled} style={{ '--at': `${((value - min) / (max - min)) * 100}%` } as any} onInput={(e) => onValue(Number((e.target as HTMLInputElement).value))} />
    </label>
  );
}
