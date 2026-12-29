import { ComponentChildren } from 'preact';

// Project descriptions from Fetch and Modrinth: Markdown with some HTML in it.
const safeHref = (u: string) => (/^https?:\/\//i.test(u) ? u : null);

/** Inline Markdown as nodes. Nothing from the text ever becomes HTML, and images are left out. */
function inline(text: string): ComponentChildren[] {
  const out: ComponentChildren[] = [];
  const re = /!\[[^\]]*\]\([^)]*\)|\[((?:[^\[\]]|!\[[^\]]*\]\([^)]*\))*)\]\(\s*<?([^\s)>]+)>?[^)]*\)|`([^`]+)`|\*\*(.+?)\*\*|__(.+?)__|~~(.+?)~~|\*([^*\s][^*]*)\*|\b_([^_\s][^_]*)_\b|(https?:\/\/[^\s<>)\]]+)/g;
  let at = 0;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text))) {
    if (m.index > at) out.push(text.slice(at, m.index));
    at = m.index + m[0].length;
    if (m[1] !== undefined) {
      const label = inline(m[1]);
      const href = safeHref(m[2]);
      if (!label.length) continue;
      out.push(
        href ? (
          <a href={href} target="_blank" rel="noreferrer nofollow">
            {label}
          </a>
        ) : (
          <>{label}</>
        )
      );
    } else if (m[3] !== undefined) out.push(<code>{m[3]}</code>);
    else if (m[4] ?? m[5]) out.push(<strong>{inline((m[4] ?? m[5])!)}</strong>);
    else if (m[6]) out.push(<s>{inline(m[6])}</s>);
    else if (m[7] ?? m[8]) out.push(<em>{inline((m[7] ?? m[8])!)}</em>);
    else if (m[9])
      out.push(
        <a href={m[9]} target="_blank" rel="noreferrer nofollow">
          {m[9]}
        </a>
      );
  }
  if (at < text.length) out.push(text.slice(at));
  return out;
}

const ENTITIES: Record<string, string> = { amp: '&', lt: '<', gt: '>', quot: '"', nbsp: ' ', '#39': "'" };
function plainHtml(text: string): string {
  return text
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/<(script|style|iframe)[\s\S]*?<\/\1>/gi, '')
    .replace(/<a\b[^>]*href=["'](https?:[^"']+)["'][^>]*>([\s\S]*?)<\/a>/gi, (_, h, t) => (t.replace(/<[^>]+>/g, '').trim() ? `[${t.replace(/<[^>]+>/g, '').trim()}](${h})` : ''))
    .replace(/<h([1-6])[^>]*>/gi, (_, n) => `\n${'#'.repeat(Number(n))} `)
    .replace(/<li[^>]*>/gi, '\n- ')
    .replace(/<(br|hr)\s*\/?>|<\/?(p|div|h[1-6]|ul|ol|details|summary|center|table|tr)\b[^>]*>/gi, '\n')
    .replace(/<\/?[a-z][^>]*>/gi, '')
    .replace(/&(#39|[a-z]+);/gi, (m, e) => ENTITIES[e.toLowerCase()] ?? m);
}

/** `html={false}` for text that isn't meant to have HTML in it: <tags> stay as they are written. */
export function Markdown({ text, html = true }: { text: string; html?: boolean }) {
  // Code is set aside first, so examples keep their tags.
  const blocks: string[] = [];
  const kept = text.replace(/\r/g, '').replace(/^ {0,3}(```|~~~)[^\n]*\n([\s\S]*?)(?:^ {0,3}\1[^\n]*$|(?![\s\S]))/gm, (_, __, code) => `\n\u0000${blocks.push(code) - 1}\u0000\n`);
  const lines = (html ? plainHtml(kept) : kept).split('\n');
  const out: ComponentChildren[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length) {
      const nodes = inline(para.join(' '));
      if (nodes.some((n) => typeof n !== 'string' || n.trim())) out.push(<p>{nodes}</p>);
    }
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    let m: RegExpExecArray | null;
    if ((m = /^\u0000(\d+)\u0000$/.exec(line.trim()))) {
      flush();
      out.push(<pre class="code">{blocks[Number(m[1])]}</pre>);
    } else if ((m = /^\s{0,3}(#{1,6})\s+(.*?)#*\s*$/.exec(line))) {
      flush();
      const nodes = inline(m[2]);
      if (nodes.length) out.push(m[1].length < 3 ? <h3>{nodes}</h3> : <h4>{nodes}</h4>);
    } else if (/^\s*([-*_=])(\s*\1){2,}\s*$/.test(line)) {
      flush();
    } else if (/^\s*\|.*\|\s*$/.test(line) && /^\s*\|?[\s:|-]+\|[\s:|-]*$/.test(lines[i + 1] || '')) {
      flush();
      const cells = (l: string) =>
        l
          .trim()
          .replace(/^\||\|$/g, '')
          .split(/(?<!\\)\|/)
          .map((c) => c.trim().replace(/\\\|/g, '|'));
      const head = cells(line);
      const rows: string[][] = [];
      i += 2;
      while (i < lines.length && /^\s*\|/.test(lines[i])) rows.push(cells(lines[i++]));
      i--;
      out.push(
        <div class="table-wrap">
          <table class="table">
            <thead>
              <tr>{head.map((c) => <th>{inline(c)}</th>)}</tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr>{r.map((c) => <td>{inline(c)}</td>)}</tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    } else if (/^\s*([-*+]|\d+[.)])\s+/.test(line)) {
      flush();
      const items: { text: string; deep: boolean }[] = [];
      const ordered = /^\s*\d/.test(line);
      while (i < lines.length) {
        const item = /^(\s*)(?:[-*+]|\d+[.)])\s+(.*)$/.exec(lines[i]);
        if (item) items.push({ text: item[2], deep: item[1].length > 1 });
        else if (lines[i].trim() && /^\s{2,}/.test(lines[i])) items[items.length - 1].text += ` ${lines[i].trim()}`;
        else break;
        i++;
      }
      i--;
      const li = items.map((x) => <li class={x.deep ? 'deep' : ''}>{inline(x.text)}</li>);
      out.push(ordered ? <ol>{li}</ol> : <ul>{li}</ul>);
    } else if (/^\s*>/.test(line)) {
      flush();
      const quote: string[] = [];
      while (i < lines.length && /^\s*>/.test(lines[i])) quote.push(lines[i++].replace(/^\s*>\s?/, ''));
      i--;
      out.push(<blockquote>{inline(quote.join(' '))}</blockquote>);
    } else if (!line.trim()) flush();
    else para.push(line.trim());
  }
  flush();
  return <div class="ext-md">{out.length ? out : <p class="faint">No description.</p>}</div>;
}
