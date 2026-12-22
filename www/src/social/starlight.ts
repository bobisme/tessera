// Adds the social card to docs pages. The other pages do it in Site.astro.
import { defineRouteMiddleware } from "@astrojs/starlight/route-data";
import { cardMeta } from "./cards";

export const onRequest = defineRouteMiddleware(async (context) => {
  const { head } = context.locals.starlightRoute;
  for (const attrs of await cardMeta(context.url.pathname, context.site)) head.push({ tag: "meta", attrs, content: "" });
});
