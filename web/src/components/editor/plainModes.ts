import type { StreamParser, StringStream } from '@codemirror/language';

// Small parsers for the text files game servers are full of and CodeMirror has no good mode for.
// The names they return are the tags of @lezer/highlight.

// ---------- key = value ----------
interface Conf {
  at: 'key' | 'sep' | 'value';
  /** The line goes on after a backslash at its end. */
  more: boolean;
  /** A closed value (quoted, a number, on/off) was read: what follows a # is a comment. */
  closed: boolean;
}
const END = '(?=\\s*(?:$|[,;#]|//))';
const NUMBER = new RegExp(`^[-+]?(?:0x[\\da-f]+|\\d+(?:\\.\\d+)?(?:e[-+]?\\d+)?)${END}`, 'i');
const SWITCH = new RegExp(`^(?:true|false|yes|no|on|off|null|none)${END}`, 'i');
const CONTINUES = /(?:^|[^\\])(?:\\\\)*\\$/;

/** .properties, .ini, .env, .cfg and .conf: `key=value`, `key: value`, `key value`, [sections] and blocks. */
export const config: StreamParser<Conf> = {
  name: 'config',
  startState: () => ({ at: 'key', more: false, closed: false }),
  blankLine(s) {
    s.more = false;
  },
  token(stream, s) {
    if (stream.sol()) {
      if (!s.more) s.at = 'key';
      s.more = CONTINUES.test(stream.string);
      s.closed = false;
    }
    if (stream.eatSpace()) return null;

    if (s.at === 'key') {
      if (stream.match(/^(?:[#;!]|\/\/)/)) {
        stream.skipToEnd();
        s.more = false;
        return 'comment';
      }
      if (stream.match(/^\[[^\]]*\]+/)) return 'heading';
      if (stream.match(/^[{}[\]<>(),]+/)) return 'bracket';
      if (stream.match(/^export(?=\s+\w)/)) return 'keyword';
      // Forge writes the type in front: B:enabled=true
      if (stream.match(/^[BCDIS]:(?=[^\s=][^=]*[=<])/)) return 'typeName';
      if (
        stream.match(/^"[^"]*"(?=\s*[=:{<"])/) ||
        stream.match(/^[^="'{]+?(?=\s*\+?=)/) ||
        stream.match(/^[^\s:={"']+(?=\s*[:{<])/) ||
        stream.match(/^[^\s="'{}]+/)
      ) {
        s.at = 'sep';
        return 'propertyName';
      }
      s.at = 'value';
    }
    if (s.at === 'sep') {
      s.at = 'value';
      if (stream.match(/^(?:\+?=|:)/)) return 'separator';
    }

    if (s.closed && stream.match(/^(?:[#;]|\/\/)/)) {
      stream.skipToEnd();
      return 'comment';
    }
    if (stream.match(NUMBER)) {
      s.closed = true;
      return 'number';
    }
    if (stream.match(SWITCH)) {
      s.closed = true;
      return 'bool';
    }
    if (stream.match(/^"(?:[^"\\]|\\.)*"/) || stream.match(/^'(?:[^'\\]|\\.)*'/)) {
      s.closed = true;
      return 'string';
    }
    if (stream.match(/^[{[<](?=\s*$)/) || stream.match(/^[\]},]+(?=\s*$)/)) return 'bracket';
    if (stream.match(/^\$\{[^}]*\}|^\{\{[^}]*\}\}/)) return 'variableName.standard';
    if (!stream.match(/^(?:(?!\$\{|\{\{).)+/)) stream.next();
    return 'string';
  },
  languageData: { commentTokens: { line: '#' } },
};

// ---------- logs ----------
export const log: StreamParser<null> = {
  name: 'log',
  startState: () => null,
  token(stream) {
    if (stream.sol() && stream.match(/^\s+at\s.*/)) return 'punctuation';
    if (stream.eatSpace()) return null;
    if (stream.match(/^\d{4}[-/]\d\d[-/]\d\d(?:[T ]\d\d:\d\d(?::\d\d)?(?:[.,]\d+)?(?:Z|[+-]\d\d:?\d\d)?)?/) || stream.match(/^\d\d:\d\d:\d\d(?:[.,]\d+)?/)) return 'punctuation';
    if (stream.match(/^(?:ERROR|SEVERE|FATAL|CRITICAL)\b/) || stream.match(/^[\w.$]*(?:Exception|Error)\b(?=:|\s*$)/)) return 'invalid';
    if (stream.match(/^WARN(?:ING)?\b/)) return 'number';
    if (stream.match(/^(?:INFO|NOTICE)\b/)) return 'string';
    if (stream.match(/^(?:DEBUG|TRACE|FINE)\b/)) return 'punctuation';
    if (stream.match(/^"[^"]*"/)) return 'string';
    if (stream.match(/^\d[\d.:]*(?![\w-])/)) return 'number';
    if (!stream.match(/^[\w$.-]+/)) stream.next();
    return null;
  },
};

// ---------- Skript ----------
const SK_WORDS = /^(?:if|else|loop|while|stop|return|set|add|remove|delete|clear|reset|to|from|of|is|isn't|are|not|and|or|trigger|wait|cancel|send|broadcast|make|give|execute|chance|exit|continue|true|false)\b/i;
export const skript: StreamParser<null> = {
  name: 'skript',
  startState: () => null,
  token(stream: StringStream) {
    const first = stream.sol();
    if (stream.eatSpace()) return null;
    if (stream.match(/^#(?!#).*/)) return 'comment';
    if (stream.match(/^"(?:[^"]|"")*"?/)) return 'string';
    if (stream.match(/^\{[^}]*\}+/)) return 'propertyName';
    if (first && stream.match(/^(?:on|command|function|options|variables|aliases|every|at|expression|effect|condition|event)\b/i)) return 'typeName';
    if (stream.match(SK_WORDS)) return 'keyword';
    if (stream.match(/^\d+(?:\.\d+)?/)) return 'number';
    if (stream.match(/^%[^%\s]+%|^[\w-]+(?=\()/)) return 'variableName.function';
    if (!stream.match(/^[\w'-]+/)) stream.next();
    return null;
  },
  languageData: { commentTokens: { line: '#' } },
};
