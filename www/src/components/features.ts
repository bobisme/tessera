import { getCollection } from "astro:content";
import { GROUPS, type Group } from "./links";

/** Every feature in reading order, and the same list split into its groups. */
export async function features() {
  const names = Object.keys(GROUPS) as Group[];
  const all = (await getCollection("features")).sort(
    (a, b) => names.indexOf(a.data.group) - names.indexOf(b.data.group) || a.data.order - b.data.order,
  );
  const groups = names.map((name) => ({ name, ...GROUPS[name], items: all.filter((item) => item.data.group === name) }));
  return { all, groups };
}
