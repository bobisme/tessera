export const LINKS = [
  { label: "Features", href: "/features/" },
  { label: "Playground", href: "/playground/" },
  { label: "Benchmarks", href: "/benchmarks/" },
  { label: "Docs", href: "/docs/" },
  { label: "GitHub", href: "https://github.com/bobisme/tessera" },
];

export const GROUPS = {
  trust: { title: "Verification & safety", about: "Contracts, inferred effects, behavioral diffs, model checking, and Lean proofs." },
  write: { title: "Language & tooling", about: "Types, synthesis, step-by-step inspection, built-in tests, and agent protocols." },
  run: { title: "Execution & performance", about: "Algorithmic rewrites, structured concurrency, fault simulation, durability, and native builds." },
} as const;
export type Group = keyof typeof GROUPS;
