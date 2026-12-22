// Checks every internal link and #anchor in dist/, that every page has a
// social card and its own description, and that links into the repo on GitHub name files that exist. Run after `bun run build`.
import { existsSync } from "node:fs";
import { join, resolve } from "node:path";

const dist = resolve(import.meta.dir, "../dist");
const repo = resolve(import.meta.dir, "../..");
const pages = new Map();
for (const path of new Bun.Glob("**/*.html").scanSync(dist)) {
  const html = await Bun.file(join(dist, path)).text();
  pages.set(`/${path.replace(/index\.html$/, "")}`, {
    ids: new Set([...html.matchAll(/\sid="([^"]+)"/g)].map((m) => m[1])),
    card: html.match(/<meta property="og:image" content="([^"]+)"/)?.[1],
    description: html.match(/<meta name="description" content="([^"]*)"/)?.[1],
    links: [...html.matchAll(/\s(?:href|src)="([^"]+)"/g)].map((m) => m[1].replaceAll("&amp;", "&")),
  });
}

const problems = new Set();
const described = new Map();
for (const [page, { links, card, description }] of pages) {
  if (!page.includes("404")) {
    if (!description) problems.add(`${page}: no description`);
    else if (described.has(description)) problems.add(`${page}: same description as ${described.get(description)}`);
    // Search engines cut off longer ones.
    else if (description.replace(/&[#\w]+;/g, "'").length > 160) problems.add(`${page}: description over 160 characters`);
    described.set(description, page);
  }
  if (!card || !existsSync(join(dist, new URL(card).pathname))) problems.add(`${page}: no social card`);
  for (const link of links) {
    const inRepo = link.match(/^https:\/\/github\.com\/bobisme\/tessera\/(?:blob|tree)\/main\/([^#?]*)/);
    if (inRepo && !existsSync(join(repo, decodeURI(inRepo[1])))) problems.add(`${page}: ${link} is not in the repo`);
    if (/^([a-z]+:|\/\/)/.test(link)) continue;
    const url = new URL(link, `http://site${page}`);
    const target = pages.get(url.pathname);
    if (!target && !existsSync(join(dist, decodeURI(url.pathname)))) problems.add(`${page}: ${link} goes nowhere`);
    else if (target && url.hash && !target.ids.has(decodeURIComponent(url.hash.slice(1)))) problems.add(`${page}: ${link} has no such heading`);
  }
}
if (problems.size) {
  console.error([...problems].join("\n"));
  process.exit(1);
}
console.log(`${pages.size} pages, no broken links`);
