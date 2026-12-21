const kinds = { '**': 'bold', '__': 'italic', '~~': 'strike', '||': 'spoilers' };

export function formatText(source) {
  // Escapes take precedence over pairs. Keep unmatched tokens as literal text.
  const tokens = source.match(/\\[\\*_~|]|\*\*|__|~~|\|\||[^\\*_~|]+|./gs) ?? [];
  const open = new Map();
  for (const [i, token] of tokens.entries()) {
    if (token.startsWith('\\') && token.length === 2) {
      tokens[i] = token[1];
    } else if (Object.hasOwn(kinds, token)) {
      const start = open.get(token);
      if (start === undefined) open.set(token, i);
      else {
        open.delete(token);
        if (i > start + 1) tokens[start] = tokens[i] = { token, end: i };
      }
    }
  }

  let msg = '';
  const extra = {};
  for (const [i, part] of tokens.entries()) {
    if (typeof part === 'string') {
      msg += part;
    } else if (i < part.end) {
      // A span containing only other boundaries would be empty after rendering.
      // Each token is scanned at most once per kind, even with overlaps.
      let nextText = i + 1;
      while (nextText < part.end && typeof tokens[nextText] !== 'string') nextText++;
      if (nextText === part.end) {
        tokens[part.end] = part.token;
        msg += part.token;
      } else {
        part.start = msg.length;
      }
    } else {
      const kind = kinds[part.token];
      const len = msg.length - part.start;
      if (kind === 'spoilers') {
        (extra.spoilers ??= []).push({ loc: part.start, len });
      } else {
        extra.richText ??= {};
        (extra.richText[kind] ??= []).push([part.start, len]);
      }
    }
  }
  return extra.richText || extra.spoilers ? { msg, extra } : { msg };
}
