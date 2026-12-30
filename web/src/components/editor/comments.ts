import { LanguageSupport, LRLanguage } from '@codemirror/language';
import type { Input, PartialParse, Tree } from '@lezer/common';

/** The parts of @lezer/lr's parse used below; it doesn't export them. */
interface Reuse {
  lastRepeat: Tree | null;
  nodeAt(pos: number): Tree | null;
}

/** Is there a comment between `pos` and the next thing that isn't a space? */
function commentAhead(input: Input, pos: number, comment: RegExp): boolean {
  for (let at = pos; at < input.length; at += 64) {
    const next = /\S/.exec(input.read(at, Math.min(input.length, at + 64)));
    if (next) return comment.test(input.read(at + next.index, Math.min(input.length, at + next.index + 2)));
  }
  return false;
}

/**
 * Long files are read in parts, and read again as they change, reusing what is known of them. The
 * rest of a list, a map or a block can start in the gap before it, and @lezer/lr 1.4.14 then jumps
 * over a comment in that gap, which stays without a color. Such a part isn't reused here, only what
 * is inside it. `comment` matches the start of a comment.
 */
export function keepComments(support: LanguageSupport, comment: RegExp): LanguageSupport {
  const wrap = (parse: PartialParse, input: Input): PartialParse => {
    const known = (parse as unknown as { fragments?: Reuse | null }).fragments;
    if (known && typeof known.nodeAt === 'function') {
      const nodeAt = known.nodeAt.bind(known);
      known.nodeAt = (pos) => {
        const node = nodeAt(pos);
        if ((!node && !known.lastRepeat) || !commentAhead(input, pos, comment)) return node;
        known.lastRepeat = null;
        return node?.type.isAnonymous ? null : node;
      };
    }
    return parse;
  };
  return new LanguageSupport((support.language as LRLanguage).configure({ wrap }), support.support);
}
