import { useEffect, useRef, useState } from 'preact/hooks';
import { reducedMotion } from '@/lib/motion';

export interface Series {
  values: number[];
  color: string;
  label: string;
}

/** Small hand-rolled SVG area chart. Values are drawn right-aligned in a fixed window. */
export function AreaChart({ series, points = 60, max, height = 92, format }: { series: Series[]; points?: number; max?: number; height?: number; format: (n: number) => string }) {
  const [hover, setHover] = useState<number | null>(null);
  const g = useRef<SVGGElement>(null);
  const sig = series.map((s) => s.values.length + ':' + s.values[s.values.length - 1]).join('|');
  const prevSig = useRef(sig);
  const W = 300;
  const H = height;
  const pad = 2;
  const all = series.flatMap((s) => s.values);
  const top = Math.max(max ?? 0, ...all, 1e-9) * (max ? 1 : 1.15);
  const step = W / (points - 1);
  // When a sample arrives the whole plot glides one step left instead of jumping.
  useEffect(() => {
    if (prevSig.current === sig) return;
    const had = prevSig.current;
    prevSig.current = sig;
    if (!had || had.startsWith('0:') || reducedMotion() || !g.current?.animate) return;
    g.current.animate([{ transform: `translateX(${step}px)` }, { transform: 'translateX(0)' }], { duration: 700, easing: 'cubic-bezier(0.22, 1, 0.36, 1)' });
  }, [sig]);
  const xy = (v: number, i: number, len: number) => {
    const x = W - (len - 1 - i) * step;
    const y = H - pad - (Math.max(0, v) / top) * (H - pad * 2);
    return [x, y] as const;
  };
  const onMove = (e: MouseEvent) => {
    const r = (e.currentTarget as SVGElement).getBoundingClientRect();
    const x = ((e.clientX - r.left) / r.width) * W;
    const fromRight = Math.round((W - x) / step);
    setHover(fromRight);
  };
  return (
    <div class="chart">
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" onMouseMove={onMove} onMouseLeave={() => setHover(null)} role="img" aria-label={series.map((s) => `${s.label} ${format(s.values[s.values.length - 1] ?? 0)}`).join(', ')}>
        {[0.25, 0.5, 0.75].map((g) => (
          <line key={g} x1="0" x2={W} y1={H * g} y2={H * g} class="chart-grid" vector-effect="non-scaling-stroke" />
        ))}
        <g ref={g}>
        {series.map((s) => {
          const vals = s.values.slice(-points);
          if (vals.length < 2) return null;
          const pts = vals.map((v, i) => xy(v, i, vals.length));
          const line = pts.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)},${y.toFixed(1)}`).join('');
          const area = `${line}L${pts[pts.length - 1][0].toFixed(1)},${H}L${pts[0][0].toFixed(1)},${H}Z`;
          return (
            <g key={s.label}>
              <path d={area} style={{ fill: s.color }} opacity="0.12" />
              <path d={line} fill="none" style={{ stroke: s.color }} stroke-width="1.5" vector-effect="non-scaling-stroke" stroke-linejoin="round" />
            </g>
          );
        })}
        </g>
        {hover !== null && hover >= 0 && hover < points ? (
          <line x1={W - hover * step} x2={W - hover * step} y1="0" y2={H} class="chart-cursor" vector-effect="non-scaling-stroke" />
        ) : null}
      </svg>
      <div class="chart-legend">
        <g ref={g}>
        {series.map((s) => {
          const vals = s.values;
          const v = hover !== null ? vals[vals.length - 1 - hover] : vals[vals.length - 1];
          return (
            <span key={s.label}>
              <i style={{ background: s.color }} />
              {s.label} <b class="tabular">{v === undefined ? '—' : format(v)}</b>
            </span>
          );
        })}
        </g>
        {hover !== null ? <span class="faint">{hover * 2}s ago</span> : null}
      </div>
    </div>
  );
}
