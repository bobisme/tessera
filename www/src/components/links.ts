export const LINKS = [
  { label: "Features", href: "/features/" },
  { label: "Playground", href: "/playground/" },
  { label: "Benchmarks", href: "/benchmarks/" },
  { label: "Docs", href: "/docs/" },
  { label: "GitHub", href: "https://github.com/bobisme/tessera" },
];

export const GROUPS = {
  trust: { title: "Checking programs", about: "What a program promises, what it can touch, and what an edit changed." },
  write: { title: "Writing programs", about: "The language, and the parts Tessera can write or test for you." },
  run: { title: "Running programs", about: "Making a clear program fast, and handling failures, waits and restarts." },
} as const;
export type Group = keyof typeof GROUPS;
