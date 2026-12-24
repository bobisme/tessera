// A small highlighter for programs that change in the browser. Fixed examples
// use the full grammar in grammars/tessera.json at build time.
const TOKENS = [
  ["comment", /#.*/y],
  ["string", /\br"[^"\n]*"?/y],
  ["string", /f?"(?:[^"\\\n]|\\.)*"?/y],
  ["number", /\b\d[\d_]*(?:\.\d+)?/y],
  ["keyword", /\b(?:use|as|pub|opaque|type|spec|effects|requires|ensures|match|if|then|else|test|bench|property|assert|for|in|and|or|not)\b/y],
  ["number", /\b(?:true|false|asc|desc|upper|lower|Some|None|Ok|Err)\b/y],
  ["builtin", /\b(?:sum|product|length|reverse|positive|sort|frequencies|take|keysByCount|selectRank|windowSum|lagDiff|scanSum|rowSum|abs|sign|sqrt|count|map|fold)\b|[∑∏↑⍖⍏⊕⧻]/y],
  ["string", /\b\p{Lu}[\p{L}\p{N}_]*/uy],
  ["operator", /\.\.[<=]?|[←→↦⇒×÷*/+=≠²≥≤∈<>|?-]/y],
  ["", /[\p{L}_][\p{L}\p{N}_]*|\s+|[^]/uy],
];

export const escape = (text) => String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

/** The source as HTML, one span per colored token. */
export function highlight(source) {
  let out = "";
  let at = 0;
  while (at < source.length) {
    for (const [kind, pattern] of TOKENS) {
      pattern.lastIndex = at;
      const match = pattern.exec(source);
      if (!match) continue;
      out += kind ? `<span class="tok-${kind}">${escape(match[0])}</span>` : escape(match[0]);
      at += match[0].length;
      break;
    }
  }
  return out;
}
