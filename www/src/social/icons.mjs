// Icon tags for every page. `bun scripts/icons.mjs` draws the files.
// favicon.svg isn't here because Starlight adds its own tag for it.
export const ICONS = [
  { tag: "link", attrs: { rel: "icon", href: "/favicon.ico", sizes: "32x32" } },
  { tag: "link", attrs: { rel: "apple-touch-icon", href: "/apple-touch-icon.png" } },
  { tag: "link", attrs: { rel: "manifest", href: "/site.webmanifest" } },
  { tag: "meta", attrs: { name: "theme-color", content: "#f3efe6", media: "(prefers-color-scheme: light)" } },
  { tag: "meta", attrs: { name: "theme-color", content: "#14171f", media: "(prefers-color-scheme: dark)" } },
];
