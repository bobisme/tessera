// Turns the repo's own Markdown into site pages, so there is no second copy to
// keep up to date. Runs before `dev` and `build`; its output is not committed.
//
//   GUIDE.md, TYPES.md, ARRAYS.md, GPU.md  → one page per "##" section
//   stdlib/1/*.tes                         → one page per module, from its
//                                            public definitions and ## comments
import { mkdirSync, readdirSync, rmSync } from "node:fs";
import { join, posix, resolve } from "node:path";
import GithubSlugger from "github-slugger";

const www = resolve(import.meta.dir, "..");
const repo = resolve(www, "..");
const out = join(www, "src/content/docs/docs/reference");
const BLOB = "https://github.com/bobisme/tessera/blob/main/";

const SOURCES = [
  { file: "GUIDE.md", slug: "guide", intro: "Using the command line", about: "How to run, check, test, inspect and generate Tessera programs from the command line." },
  { file: "TYPES.md", slug: "types", intro: "Types and shapes", about: "How Tessera infers types, sizes and ranges, and how to write them down where they matter." },
  { file: "ARRAYS.md", slug: "arrays", intro: "Shape-polymorphic arrays", about: "Arrays with named dimensions in Tessera: matrix products, broadcasting, contractions and gradients." },
  { file: "GPU.md", slug: "gpu", intro: "GPU compilation", about: "Compile Tessera programs to NVIDIA GPU code, and see which programs are supported." },
];

/** Split Markdown at its headings, ignoring "#" lines inside code blocks. */
function sections(text) {
  const parts = [{ title: null, lines: [] }];
  let fence = null;
  for (const line of text.split("\n")) {
    const mark = line.match(/^\s*(`{3,}|~{3,})/)?.[1];
    if (mark && (!fence || (mark[0] === fence[0] && mark.length >= fence.length))) fence = fence ? null : mark;
    const heading = !fence && line.match(/^(#{1,6}) (.*)$/);
    if (heading?.[1] === "##") parts.push({ title: heading[2], lines: [] });
    else if (heading?.[1] === "#") continue;
    else if (heading) parts.at(-1).lines.push({ level: heading[1].length, title: heading[2] });
    else parts.at(-1).lines.push(line);
  }
  return parts;
}

const plain = (title) => title.replace(/`/g, "");
const slugOf = (title) => new GithubSlugger().slug(title);

// First pass: find which page every heading lands on.
const anchors = {};
const pages = [];
for (const source of SOURCES) {
  const slugger = new GithubSlugger();
  anchors[source.file] = { "": `/docs/reference/${source.slug}/` };
  for (const [order, part] of sections(await Bun.file(join(repo, source.file)).text()).entries()) {
    const anchor = part.title && slugger.slug(part.title);
    const url = `/docs/reference/${source.slug}/${anchor ? `${anchor}/` : ""}`;
    if (anchor) anchors[source.file][anchor] = url;
    for (const line of part.lines)
      if (line.title) anchors[source.file][slugger.slug(line.title)] = `${url}#${slugOf(line.title)}`;
    pages.push({ source, part, order, url, path: join(out, source.slug, `${anchor || "index"}.md`) });
  }
}

/** The start of a page's first paragraph, for search results and link previews. */
function summary(markdown, title) {
  const prose = markdown.replace(/^\s*(`{3,}|~{3,})[\s\S]*?^\s*\1\s*$/gm, "\n");
  const first = prose.split(/\n\s*\n/).map((part) => part.trim()).find((part) => /^[\p{L}`[*]/u.test(part) && !/^\* /.test(part));
  const text = (first ?? "").replace(/\[([^\]]*)\]\([^)]*\)/g, "$1").replace(/[`*]/g, "").replace(/\s+/g, " ");
  const lead = `${title}: `;
  const room = 155 - lead.length;
  if (!text) return `${title}, from the Tessera reference.`;
  if (text.length <= room) return lead + text.replace(/(?<=[.?!]) [^.?!]*:$/, "").replace(/:$/, ".");
  // Prefer whole sentences, unless that leaves very little.
  const whole = text.slice(0, room + 1).match(/^.*[.?!](?= )/)?.[0];
  if (whole?.length >= 50) return lead + whole;
  return `${lead}${text.slice(0, room).replace(/[\s,;:(]+\S*$/, "")}…`;
}

const missing = [];
function link(target, from) {
  if (/^[a-z]+:/.test(target)) return target;
  const [path, hash = ""] = target.split("#");
  const file = path || from;
  if (anchors[file]) {
    const url = anchors[file][hash];
    if (!url) missing.push(`${from}: ${target}`);
    return url ?? anchors[file][""];
  }
  return `${BLOB}${posix.normalize(file)}${hash ? `#${hash}` : ""}`;
}

rmSync(out, { recursive: true, force: true });
const write = (path, title, order, body, edit, description) =>
  Bun.write(
    path,
    `---\ntitle: ${JSON.stringify(title)}\n${description ? `description: ${JSON.stringify(description)}\n` : ""}editUrl: ${edit}\nsidebar:\n  order: ${order}\n---\n\n${body.trim()}\n`,
  );

for (const { source, part, order, path } of pages) {
  let code = false;
  const body = part.lines.map((line) => {
    if (line.title) return `${"#".repeat(line.level - 1)} ${line.title}`;
    if (/^\s*(`{3,}|~{3,})/.test(line)) code = !code;
    // The guide runs commands from a checkout; readers here have `tessera`.
    if (code) return line.replace(/cargo run (-q )?-- /g, "tessera ");
    // Leave `code spans` alone, and rewrite links everywhere else.
    return line.split(/(`[^`]*`)/).map((piece, i, all) =>
      i % 2 && !all[i + 1]?.startsWith("](") ? piece : piece.replace(/\]\(([^)\s]+)\)/g, (_, target) => `](${link(target, source.file)})`),
    ).join("");
  });
  const title = plain(part.title ?? source.intro);
  await write(path, title, order, body.join("\n"), `${BLOB}${source.file}`, part.title ? summary(body.join("\n"), title) : source.about);
}

// The standard library: public definitions with the ## comment above them.
const modules = readdirSync(join(repo, "stdlib/1")).filter((name) => name.endsWith(".tes") && name !== "lib.tes").sort();
const listed = [];
for (const [order, file] of modules.entries()) {
  const name = file.slice(0, -4);
  const items = [];
  let docs = [];
  const lines = (await Bun.file(join(repo, "stdlib/1", file)).text()).split("\n");
  for (const [i, line] of lines.entries()) {
    if (line.startsWith("##")) docs.push(line.replace(/^## ?/, ""));
    else {
      const found = line.match(/^pub ((?:opaque )?type )?(?!use\b)([\p{L}_][\p{L}\p{N}_]*)(.*)$/u);
      if (found) {
        // Print the signature: everything before the ←, or the whole type unless it is opaque.
        const head = found[1] === "type " ? line.slice(4) : line.slice(4).replace(/\s*←.*$/, "");
        items.push({ name: found[2], head, docs: docs.join("\n"), line: i + 1 });
      }
      docs = [];
    }
  }
  if (!items.length) continue;
  listed.push({ name, count: items.length, first: items.slice(0, 4).map((item) => `\`${item.name}\``).join(", ") });
  const body = [
    `\`\`\`tessera\nuse std.${name} (${items[0].name})\n\`\`\``,
    ...items.map((item) => `## \`${item.name}\`\n\n\`\`\`tessera\n${item.head}\n\`\`\`\n\n${item.docs || "_Not documented yet._"}\n\n[Source](${BLOB}stdlib/1/${file}#L${item.line})`),
  ].join("\n\n");
  await write(join(out, "stdlib", `${name.toLowerCase()}.md`), `std.${name}`, order + 1, body, `${BLOB}stdlib/1/${file}`, `Signatures and notes for Tessera's std.${name} module, including ${items.slice(0, 3).map((item) => item.name).join(", ")}.`);
}
await write(
  join(out, "stdlib", "index.md"),
  "Standard library",
  0,
  `The library ships inside Tessera, so importing it needs no download. These pages are built from the comments in its source.\n\n| Module | Definitions | Including |\n|---|---:|---|\n${listed.map((m) => `| [\`std.${m.name}\`](/docs/reference/stdlib/${m.name.toLowerCase()}/) | ${m.count} | ${m.first} |`).join("\n")}`,
  `${BLOB}stdlib/1`,
  "Every module in Tessera's standard library, with the signatures and notes for its public definitions.",
);

if (missing.length) console.warn(`links to headings that don't exist:\n  ${missing.join("\n  ")}`);
console.log(`${pages.length} guide pages, ${listed.length} library modules`);
