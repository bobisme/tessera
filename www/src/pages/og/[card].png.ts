// Draws the social cards at build time: 1200 × 630, text on the left and the
// landing page's mosaic running off the right edge.
import { readFile } from "node:fs/promises";
import type { APIRoute } from "astro";
import satori from "satori";
import sharp from "sharp";
import { cards, type Card } from "../../social/cards";
import { mosaic, type Glaze } from "../../social/mosaic";

export async function getStaticPaths() {
  return [...(await cards())].map(([card, props]) => ({ params: { card }, props }));
}

const WIDTH = 1200;
const HEIGHT = 630;
const TILE = 30;
const COLUMNS = 15;
const EDGE = WIDTH - COLUMNS * TILE;

// tokens.css in hex, because the renderer doesn't read oklch.
const GROUND = "#f3efe6";
const INK = "#232837";
const INK_SOFT = "#50555f";
const GLAZE: Record<Glaze, string> = { lapis: "#27478f", "lapis-pale": "#a4bce0", stone: "#d8d0c1", ochre: "#dca847", terracotta: "#bb4a2c" };

const font = (path: string) => readFile(`node_modules/@fontsource/${path}-normal.woff`);
const fonts = Promise.all([font("young-serif/files/young-serif-latin-400"), font("schibsted-grotesk/files/schibsted-grotesk-latin-400")]);

const tiles = mosaic(COLUMNS, HEIGHT / TILE, TILE)
  .map((t) => `<path d="${t.d}" fill="${GLAZE[t.glaze]}" opacity="${t.shade}"/>`)
  .join("");
// The four-tile logo from Logo.astro.
const logo = `<g transform="translate(64 60) scale(1.75)"><path fill="${GLAZE.lapis}" d="M1 1.6 10.8 1 11 10.9 1.5 11Z"/><path fill="${GLAZE.ochre}" d="M13.2 1.3 23 1 22.6 10.7 13 11Z"/><path fill="${GLAZE.terracotta}" d="M1.2 13 10.9 13.3 10.7 23 1 22.6Z"/><path fill="none" stroke="${INK_SOFT}" stroke-width="1.4" d="M13.7 13.7 22.3 13.4 22.4 22.3 13.5 22.4Z"/></g>`;

const el = (style: object, children: unknown) => ({ type: "div", key: null, props: { style: { display: "flex", ...style }, children } });

const curl = (words: string) => words.replace(/(?<=\p{L})'(?=\p{L})/gu, "’");

export const GET: APIRoute<Card> = async ({ props }) => {
  const title = curl(props.title);
  const text = props.text && curl(props.text);
  const [serif, sans] = await fonts;
  const size = title.length > 50 ? 58 : title.length > 24 ? 66 : 76;
  const page = el({ boxSizing: "border-box", width: EDGE, height: HEIGHT, flexDirection: "column", justifyContent: "space-between", padding: "58px 56px 60px 64px", fontFamily: "Young Serif", color: INK }, [
    el({ paddingLeft: 60, fontSize: 36 }, "Tessera"),
    el({ flexDirection: "column" }, [
      el({ fontSize: size, lineHeight: 1.12, letterSpacing: "-0.015em", textWrap: "balance" }, title),
      ...(text ? [el({ marginTop: 26, fontFamily: "Schibsted Grotesk", fontSize: 32, lineHeight: 1.4, color: INK_SOFT }, text)] : []),
    ]),
  ]);
  const drawn = await satori(page as Parameters<typeof satori>[0], {
    width: EDGE,
    height: HEIGHT,
    fonts: [
      { name: "Young Serif", data: serif, weight: 400 },
      { name: "Schibsted Grotesk", data: sans, weight: 400 },
    ],
  });
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${WIDTH}" height="${HEIGHT}"><rect width="100%" height="100%" fill="${GROUND}"/><g transform="translate(${EDGE})">${tiles}</g>${logo}${drawn}</svg>`;
  const png = await sharp(Buffer.from(svg)).png({ palette: true, quality: 95 }).toBuffer();
  return new Response(new Uint8Array(png), { headers: { "Content-Type": "image/png" } });
};
