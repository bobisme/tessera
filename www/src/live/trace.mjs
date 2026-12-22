// Reads `tessera inspect` output into steps. Used at build time for recorded
// traces and in the browser for live ones.

const STEP = /^%(\d+)(?: = (.*?))? : (\S+(?:\[[^\]]*\])?) = (.*)$/;
const refs = (expression) => [...new Set([...expression.matchAll(/%(\d+)/g)].map((m) => +m[1]))];

// "KeysByCount { descending: true } %1" → "keysByCount desc"
function stepName(expression) {
  return expression
    .replace(/\s*%\d+/g, "")
    .replace("KeysByCount { descending: true }", "keysByCount desc")
    .replace("KeysByCount { descending: false }", "keysByCount asc")
    .replace(/\((\d+)\)/, " $1")
    .replace(/^[A-Z]/, (c) => c.toLowerCase())
    .trim();
}

/** Returns {steps, result}, or null for a layout it doesn't know. */
export function parseTrace(text) {
  const steps = [];
  let open;
  let result;
  for (const line of text.split("\n")) {
    if (/^⟨/.test(line)) result = line;
    else if (/^%\d+/.test(line)) {
      const match = line.match(STEP);
      if (match) {
        const [, id, expression = "", type, value] = match;
        steps.push({ id: +id, name: stepName(expression), type, value, from: refs(expression) });
      } else {
        // An indexed sum: a header, its inner steps, then "Sum … : Int = value".
        const head = line.match(/^%(\d+) = Indexed %(\d+) result: (∑\S*)/);
        if (!head) return null;
        open = { id: +head[1], name: `${head[3]} over every ${head[3].includes(",") ? "pair" : "item"}`, from: [+head[2]] };
      }
    } else if (open) {
      const end = line.match(/^\s+Sum .* : (\S+) = (\S+)$/);
      if (end) {
        steps.push({ ...open, type: end[1], value: end[2] });
        open = undefined;
      }
    }
  }
  return steps.length && result ? { steps, result } : null;
}

const SHOWN = 24;
const escape = (text) => String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);

function chips(value, type) {
  let items = [{ key: value }];
  let single = true;
  if (type.startsWith("OrderedCounts")) {
    items = [...value.matchAll(/\((-?\d+), (\d+)\)/g)].map(([, key, count]) => ({ key, count }));
    single = false;
  } else if (/^\[[^[]*\]$/.test(value)) {
    items = value.slice(1, -1).split(", ").filter(Boolean).map((key) => ({ key }));
    single = false;
  }
  const shown = items.slice(0, SHOWN).map(({ key, count }) => `<span class="chip" data-key="${escape(key)}">${escape(key)}${count ? `<small>×${count}</small>` : ""}</span>`);
  if (!items.length) shown.push('<span class="trace-more">empty</span>');
  if (items.length > SHOWN) shown.push(`<span class="trace-more">+ ${items.length - SHOWN} more</span>`);
  return `<span class="trace-value${single ? " is-single" : ""}">${shown.join("")}</span>`;
}

/** The trace as HTML: one row per step, one tile per value. */
export function traceHtml({ steps, result }) {
  const rows = steps.map((step) => {
    const from = step.from.length ? `step ${step.id}, from ${step.from.join(" and ")}` : `step ${step.id}`;
    return `<li data-id="${step.id}" data-from="${step.from.join(" ")}"><span class="trace-name">${escape(step.name || `value ${step.id}`)}<small>${from}</small></span>${chips(step.value, step.type)}</li>`;
  });
  return `<ol>${rows.join("")}</ol><p class="trace-result">${escape(result)}</p>`;
}

/** Point at a value to see everywhere it goes, or at a step to see its inputs. */
export function linkTrace(root) {
  const mark = (target) => {
    const key = target?.closest(".chip")?.dataset.key;
    const from = target?.closest("li")?.dataset.from.split(" ") ?? [];
    for (const chip of root.querySelectorAll(".chip")) chip.classList.toggle("is-same", chip.dataset.key === key);
    for (const row of root.querySelectorAll("li")) row.classList.toggle("is-source", from.includes(row.dataset.id));
  };
  root.addEventListener("pointerover", (event) => mark(event.target));
  root.addEventListener("pointerleave", () => mark());
}
