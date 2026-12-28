// Small JSON → YAML serializer for showing node configuration files.
function scalar(v: unknown): string {
  if (v === null || v === undefined) return 'null';
  if (typeof v === 'boolean' || typeof v === 'number') return String(v);
  const s = String(v);
  if (s === '') return '""';
  if (/^[\w./@:-]+$/.test(s) && !/^(true|false|null|yes|no|on|off|~|-?\d[\d._]*|0x[0-9a-f]+)$/i.test(s) && !s.includes(': ') && !s.startsWith('-') && !s.endsWith(':')) return s;
  return JSON.stringify(s);
}

function emit(v: unknown, indent: number, out: string[], prefix: string) {
  const pad = '  '.repeat(indent);
  if (Array.isArray(v)) {
    if (!v.length) {
      out.push(`${prefix} []`);
      return;
    }
    out.push(prefix);
    for (const item of v) {
      if (item && typeof item === 'object') {
        const sub: string[] = [];
        emit(item, indent + 1, sub, '');
        // first line of the nested block goes after "- "
        const lines = sub.filter((l) => l !== '');
        if (lines.length) {
          out.push(`${pad}- ${lines[0].trimStart()}`);
          for (const l of lines.slice(1)) out.push(l);
        } else out.push(`${pad}- {}`);
      } else out.push(`${pad}- ${scalar(item)}`);
    }
    return;
  }
  if (v && typeof v === 'object') {
    const entries = Object.entries(v as Record<string, unknown>);
    if (!entries.length) {
      out.push(`${prefix} {}`);
      return;
    }
    if (prefix) out.push(prefix);
    for (const [k, val] of entries) {
      const key = `${pad}${scalar(k)}:`;
      if (val && typeof val === 'object') emit(val, indent + 1, out, key);
      else out.push(`${key} ${scalar(val)}`);
    }
    return;
  }
  out.push(`${prefix} ${scalar(v)}`);
}

export function toYaml(v: unknown): string {
  const out: string[] = [];
  emit(v, 0, out, '');
  return out.filter((l, i) => !(i === 0 && l === '')).join('\n') + '\n';
}
