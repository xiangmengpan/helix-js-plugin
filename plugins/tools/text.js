'use strict';

// Shared display-width helpers for node-side plugin tests. The real host
// implementation lives in helix.text (Rust) and sdk_prelude forwards it.
const WIDE_CHAR = /[\u1100-\u115F\u2E80-\uA4CF\uAC00-\uD7A3\uF900-\uFAFF\uFE30-\uFE4F\uFF00-\uFF60\uFFE0-\uFFE6\u{1F300}-\u{1F64F}]/u;

function charWidth(ch) {
  return WIDE_CHAR.test(ch) ? 2 : 1;
}

function width(value) {
  let total = 0;
  for (const ch of String(value ?? '')) total += charWidth(ch);
  return total;
}

function truncate(value, maxWidth) {
  let out = '';
  let used = 0;
  for (const ch of String(value ?? '')) {
    const w = charWidth(ch);
    if (used + w > maxWidth) break;
    out += ch;
    used += w;
  }
  return out;
}

function pad(value, targetWidth) {
  const text = String(value ?? '');
  return text + ' '.repeat(Math.max(0, targetWidth - width(text)));
}

function tailFit(value, maxWidth) {
  const chars = Array.from(String(value ?? ''));
  let total = 0;
  for (const ch of chars) total += charWidth(ch);
  const drop = Math.max(0, total - Math.max(0, maxWidth));
  let offset = 0;
  let start = 0;
  while (start < chars.length && offset < drop) {
    offset += charWidth(chars[start]);
    start += 1;
  }
  return { text: chars.slice(start).join(''), offset };
}

function ellipsis(value, maxWidth) {
  const text = String(value ?? '');
  if (width(text) <= maxWidth) return text;
  return truncate(text, Math.max(1, maxWidth - 1)) + '…';
}

module.exports = { width, truncate, pad, tailFit, ellipsis };
