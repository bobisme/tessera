// The image a page shows when someone shares its link. Feature pages and the
// hand-written docs each get their own; generated reference pages share the
// docs card. src/pages/og/[card].png.ts draws them.
import { getCollection } from "astro:content";

export interface Card {
  title: string;
  text?: string;
}

const HOME: Card = { title: "Verify what agents write, without reading the code." };

let found: Promise<Map<string, Card>> | undefined;

export const cards = () =>
  (found ??= (async () => {
    const list = new Map<string, Card>([
      ["home", HOME],
      ["features", { title: "Features", text: "Recorded examples, live runs, and explicit limits for every part of the language." }],
      ["playground", { title: "Playground", text: "Run the Tessera CLI directly in your browser via WebAssembly." }],
      ["benchmarks", { title: "Benchmarks against Rust", text: "Single-core kernels and one full application—wins and losses." }],
    ]);
    for (const { id, data } of await getCollection("features")) list.set(`features-${id}`, { title: data.title, text: data.summary });
    for (const { id, data } of await getCollection("docs")) {
      if (!id.startsWith("docs/reference/")) list.set(id.replaceAll("/", "-"), { title: data.title, text: data.description });
    }
    return list;
  })());

/** Meta tags for the card belonging to a page. */
export async function cardMeta(pathname: string, site: URL | undefined) {
  const list = await cards();
  const own = pathname.split("/").filter(Boolean).join("-") || "home";
  const name = list.has(own) ? own : own.startsWith("docs-") ? "docs" : "home";
  const { title, text } = list.get(name)!;
  const image = new URL(`/og/${name}.png`, site).href;
  const alt = `${text ? `${title}. ${text}` : `Tessera. ${title}`} Beside it, a mosaic of colored tiles being sorted.`;
  return [
    { property: "og:image", content: image },
    { property: "og:image:type", content: "image/png" },
    { property: "og:image:width", content: "1200" },
    { property: "og:image:height", content: "630" },
    { property: "og:image:alt", content: alt },
    { name: "twitter:site", content: "@bobisme" },
    { name: "twitter:image", content: image },
    { name: "twitter:image:alt", content: alt },
  ];
}
