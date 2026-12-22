// Numbers being sorted, laid as tiles: the top row is the input, and each row
// below shows the same numbers after a few more passes of odd-even
// transposition sort, until the last row is in order. The color is the value.
// Drawn on the landing page and on every social card.
const GLAZES = ["lapis", "lapis-pale", "stone", "ochre", "terracotta"] as const;
export type Glaze = (typeof GLAZES)[number];

export function mosaic(columns: number, rows: number, size: number) {
  // A fixed seed, so every build lays the same floor.
  let seed = 20;
  const random = () => {
    seed = (seed * 1664525 + 1013904223) % 4294967296;
    return seed / 4294967296;
  };
  const values = Array.from({ length: columns }, (_, i) => i);
  for (let i = columns - 1; i > 0; i--) {
    const j = Math.floor(random() * (i + 1));
    [values[i], values[j]] = [values[j], values[i]];
  }
  const sorted = (list: number[]) => list.every((v, i) => !i || list[i - 1] < v);
  const passes = [values.slice()];
  for (let pass = 0; !sorted(values); pass++) {
    for (let i = pass % 2; i + 1 < columns; i += 2) {
      if (values[i] > values[i + 1]) [values[i], values[i + 1]] = [values[i + 1], values[i]];
    }
    passes.push(values.slice());
  }
  const shown = Array.from({ length: rows }, (_, r) => passes[Math.round((r / (rows - 1)) * (passes.length - 1))]);

  return shown.flatMap((row, y) =>
    row.map((v, x) => {
      // Hand-cut: every corner is a little off.
      const nudge = () => (random() - 0.5) * 0.16;
      const corners = [[0.07, 0.07], [0.93, 0.07], [0.93, 0.93], [0.07, 0.93]];
      const points = corners.map(([cx, cy]) => `${((x + cx + nudge()) * size).toFixed(1)} ${((y + cy + nudge()) * size).toFixed(1)}`);
      return {
        glaze: GLAZES[Math.floor((v / columns) * GLAZES.length)] as Glaze,
        d: `M${points.join("L")}Z`,
        shade: (0.84 + random() * 0.16).toFixed(2),
      };
    }),
  );
}
