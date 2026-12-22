// Syntax colors, taken from the glazes in tokens.css. Shiki needs hex.
const theme = (name, type, c) => ({
  name,
  type,
  colors: { "editor.background": c.ground, "editor.foreground": c.ink },
  tokenColors: [
    { scope: ["comment"], settings: { foreground: c.comment, fontStyle: "italic" } },
    { scope: ["string"], settings: { foreground: c.verdigris } },
    { scope: ["constant.numeric", "constant.language"], settings: { foreground: c.ochre } },
    { scope: ["keyword"], settings: { foreground: c.terracotta } },
    { scope: ["keyword.operator"], settings: { foreground: c.operator } },
    { scope: ["entity.name.function", "support.function"], settings: { foreground: c.lapis } },
    { scope: ["support.type"], settings: { foreground: c.verdigris } },
    { scope: ["punctuation"], settings: { foreground: c.operator } },
  ],
});

export const light = theme("tessera-light", "light", {
  ground: "#fbf9f4",
  ink: "#2a2d3a",
  comment: "#6d6a63",
  lapis: "#27478f",
  terracotta: "#a23c22",
  ochre: "#835500",
  verdigris: "#1c675e",
  operator: "#6a6153",
});

export const dark = theme("tessera-dark", "dark", {
  ground: "#1b1e29",
  ink: "#ece7db",
  comment: "#9a978f",
  lapis: "#a3bbf5",
  terracotta: "#f0997e",
  ochre: "#e8c06a",
  verdigris: "#86cdbf",
  operator: "#b8ae9b",
});
