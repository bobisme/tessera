import { defineCollection } from "astro:content";
import { glob } from "astro/loaders";
import { z } from "astro/zod";
import { docsLoader } from "@astrojs/starlight/loaders";
import { docsSchema } from "@astrojs/starlight/schema";

export const collections = {
  docs: defineCollection({ loader: docsLoader(), schema: docsSchema() }),
  features: defineCollection({
    loader: glob({ pattern: "*.mdx", base: "./src/content/features" }),
    schema: z.object({
      title: z.string(),
      // One sentence that says what the feature does.
      summary: z.string(),
      group: z.enum(["trust", "write", "run"]),
      order: z.number(),
      docs: z.array(z.object({ label: z.string(), href: z.string() })).default([]),
      // What it can't do yet. Shown on every feature page.
      limits: z.array(z.string()).min(1),
    }),
  }),
};
