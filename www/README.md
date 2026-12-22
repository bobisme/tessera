# Tessera website

The landing page, feature pages, playground, benchmarks and docs, built with [Astro](https://astro.build) and [Starlight](https://starlight.astro.build).

From the top of the repo, with [mise](https://mise.jdx.dev) and [just](https://just.systems):

```sh
just www-serve    # preview; the first run builds Tessera for the browser, a few minutes
just www-deploy   # check, then publish to https://tessera.bob.cx
```

The `bun run` commands below run in this directory.

## Where things are

| To change | Edit |
|---|---|
| The landing page | `src/pages/index.astro` |
| A feature page, or add one | `src/content/features/*.mdx` |
| A docs page | `src/content/docs/docs/*.mdx`, and the sidebar in `astro.config.mjs` |
| Command guide, types, arrays, GPU | `GUIDE.md`, `TYPES.md`, `ARRAYS.md` and `GPU.md` at the top of the repo |
| Standard library pages | the `##` comments in `stdlib/1/*.tes` |
| The image shown when a page is shared | `src/social/cards.ts` for its words, `src/pages/og/[card].png.ts` for its look |
| The icon | `public/favicon.svg`, then `bun scripts/icons.mjs` |
| Colors and fonts | `src/styles/tokens.css`, and `code-themes.mjs` for syntax |

`bun run sync` splits the guides and reads the standard library into `src/content/docs/docs/reference/`. `dev` and `build` run it first, and its output isn't committed.

## Examples

Programs and commands live in `src/examples/examples.mjs`. Show one with `<Example id="…" />`. The output beside it is recorded, never typed by hand:

```sh
cargo build --release     # from the top of the repo
bun run record
```

Set `TESSERA` to use another binary. Examples marked `lean: true` need Lean 4.36.0 on `PATH`; without it they keep their last recording.

The notes beside the program on the landing page come from the `notes…` examples. `src/live/notes.mjs` puts the compiler's conditions in plainer words, and shows any it doesn't know as they are.

## Before publishing

```sh
bun run wasm      # if the language changed: builds the latest commit for the browser
bun run record    # if the language changed: refreshes the example outputs, to commit
just www-deploy   # builds Tessera, runs `check`, then uploads to Cloudflare
```

`check` runs every example again and fails if an output changed, then builds the site and checks its links. The site lives at `https://tessera.bob.cx` as plain files on Cloudflare Workers, set up in `wrangler.jsonc`. Set `SITE` to build for another address; it has to be the top of a domain.

`src/data/frozen.json` comes from `bun scripts/bench.mjs`. The other numbers on the benchmarks page are typed into `src/pages/benchmarks.astro` with the revision they came from.
