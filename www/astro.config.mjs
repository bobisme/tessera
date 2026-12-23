import { defineConfig } from "astro/config";
import starlight from "@astrojs/starlight";
import tessera from "./grammars/tessera.json" with { type: "json" };
import { ICONS } from "./src/social/icons.mjs";
import { light, dark } from "./src/styles/code-themes.mjs";

const generated = (label, slug, collapsed = true) => ({
  label,
  collapsed,
  items: [{ autogenerate: { directory: `docs/reference/${slug}` } }],
});

export default defineConfig({
  // Used for canonical links and the sitemap. Set SITE to build for another address.
  site: process.env.SITE ?? "https://tessera.bob.cx",
  trailingSlash: "always",
  integrations: [
    starlight({
      title: "Tessera",
      description: "An effect-tracked functional language built so you can trust what agents write without reading the code.",
      favicon: "/favicon.svg",
      head: ICONS,
      routeMiddleware: "./src/social/starlight.ts",
      customCss: ["./src/styles/fonts.css", "./src/styles/tokens.css", "./src/styles/components.css", "./src/styles/docs.css"],
      components: {
        SiteTitle: "./src/components/docs/SiteTitle.astro",
        SocialIcons: "./src/components/docs/SiteLinks.astro",
      },
      expressiveCode: {
        themes: [dark, light],
        defaultProps: { frame: "none" },
        shiki: { langs: [tessera], langAlias: { tes: "tessera" } },
        styleOverrides: {
          borderRadius: "2px",
          borderColor: "var(--grout)",
          codeFontFamily: "var(--mono)",
          codeFontSize: "0.875rem",
          uiFontFamily: "var(--mono)",
          frames: { shadowColor: "transparent" },
        },
      },
      sidebar: [
        {
          label: "Start here",
          items: ["docs", "docs/install", "docs/connect-an-agent", "docs/review-an-edit"],
        },
        {
          label: "Language & verification",
          items: ["docs/first-program", "docs/write-a-spec", "docs/tests", "docs/syntax"],
        },
        {
          label: "Reference",
          items: [
            "docs/primitives",
            generated("Standard library", "stdlib"),
            generated("Command guide", "guide"),
            generated("Types", "types"),
            generated("Arrays", "arrays"),
            generated("GPU", "gpu"),
          ],
        },
        { label: "Project", items: ["docs/status"] },
      ],
    }),
  ],
});
