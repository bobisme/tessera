// The figures that run Tessera: example Run buttons, the pair-sum race, the
// state-machine search and the recorded run.
import { DAY1, ORDER, examples } from "../examples/examples.mjs";
import { busy, el, press, supported, tessera, textOf, timeText } from "./runtime.mjs";

/* ---------- Run buttons on examples ---------- */

export function example(root) {
  const button = root.querySelector("[data-go]");
  if (!button || !supported()) return;
  const { files, args, stdin = "", keep, pick } = examples[root.dataset.example];
  const output = root.querySelector("[data-output]");
  const status = root.querySelector("[data-status]");
  button.hidden = false;
  button.addEventListener("click", async () => {
    button.disabled = true;
    status.textContent = busy();
    try {
      const result = await tessera(args.split(" "), files, stdin);
      const text = textOf(result);
      output.textContent = pick
        ? pick(result.stdout)
        : keep
          ? text.split("\n").filter((line) => keep.test(line)).join("\n")
          : text;
      status.textContent = `ran here in ${timeText(result.ms)}`;
      root.querySelector("details")?.setAttribute("open", "");
    } catch (error) {
      status.textContent = error.message;
    }
    button.disabled = false;
  });
}

/* ---------- The race ---------- */

export function race(root) {
  if (!supported()) return;
  const controls = root.querySelector("[data-sizes]");
  const says = root.querySelector("[data-says]");
  const lanes = Object.fromEntries([...root.querySelectorAll("[data-lane]")].map((lane) => [lane.dataset.lane, lane]));
  const { files } = examples["plan-spread"];
  const numbers = (n) => Array.from({ length: n }, (_, i) => ((i * 73) % 251) - 125).join(" ");

  async function start(n) {
    press(controls, (node) => +node.dataset.n === n);
    for (const node of controls.children) node.disabled = true;
    says.textContent = busy();
    try {
      const stdin = numbers(n);
      // One small run of each first, so neither pays for warming up.
      for (const verb of ["inspect", "run"]) await tessera([verb, "spread.tes"], files, numbers(200));
      const planned = await tessera(["run", "spread.tes"], files, stdin);
      const direct = await tessera(["inspect", "spread.tes"], files, stdin);
      const most = Math.max(planned.ms, direct.ms);
      for (const [name, { ms }] of [["planned", planned], ["direct", direct]]) {
        lanes[name].querySelector("i").style.width = `${Math.max(0.4, (ms / most) * 100)}%`;
        lanes[name].querySelector("b").textContent = timeText(ms);
      }
      const answer = planned.stdout.trim();
      const pairs = (n * n).toLocaleString("en-US");
      says.textContent = direct.stdout.trimEnd().endsWith(answer)
        ? `${pairs} pairs. Both answered ${answer.replace(/[⟨⟩]|result: /g, "")}.`
        : "The two answers differ. That should never happen; please report it.";
    } catch (error) {
      says.textContent = error.message;
    }
    for (const node of controls.children) node.disabled = false;
  }
  for (const node of controls.children) node.addEventListener("click", () => start(+node.dataset.n));
  root.hidden = false;
}

/* ---------- The state machine search ---------- */

const pause = (ms) => new Promise((done) => setTimeout(done, ms));
const calm = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

export function machine(root) {
  if (!supported()) return;
  const steps = root.querySelector("[data-steps]");
  const says = root.querySelector("[data-says]");
  const path = root.querySelector("[data-path]");
  const plot = root.querySelector("svg");
  let turn = 0;

  const light = (kind, name) => {
    const node = [...plot.querySelectorAll(`[data-${kind}]`)].find((item) => item.dataset[kind] === name);
    if (!node) return;
    node.classList.add("is-lit");
    // On a phone the diagram is wider than the screen, so follow the search.
    const frame = plot.parentElement;
    const box = node.getBoundingClientRect();
    const view = frame.getBoundingClientRect();
    const left = frame.scrollLeft + box.left + box.width / 2 - view.left - view.width / 2;
    if (kind === "state") frame.scrollTo({ left, behavior: calm() ? "auto" : "smooth" });
  };

  async function search(step) {
    const mine = ++turn;
    press(steps, (node) => node.dataset.step === step);
    plot.classList.toggle("is-fixed", step === "stepFixed");
    for (const node of plot.querySelectorAll(".is-lit")) node.classList.remove("is-lit");
    path.replaceChildren();
    says.textContent = busy("Searching");
    try {
      const args = `machine inspect order.tes --step ${step} --to DuplicateShipment --max-depth 8 --max-steps 200`;
      const result = await tessera(args.split(" "), { "order.tes": ORDER });
      if (mine !== turn) return;
      if (result.code !== 0) throw new Error(textOf(result));
      const found = JSON.parse(result.stdout).reachability;
      const tried = `${found.attempted_steps} steps in ${timeText(result.ms)}`;
      if (found.status === "unreachable") {
        const events = found.event_alphabet.length;
        const states = found.attempted_steps / events;
        // Every state the fixed version can reach was tried with every event.
        for (const node of plot.querySelectorAll("[data-state]:not(.is-bad)"))
          if (node.dataset.state !== "Shipping(true)") node.classList.add("is-lit");
        says.textContent = `Unreachable: ${states} states × ${events} events, all tried. ${tried}.`;
        return;
      }
      if (found.status !== "reachable") {
        says.textContent = `Unknown within the search limits. ${tried}.`;
        return;
      }
      says.textContent = `Reachable. The shortest history has ${found.witness.length} events. ${tried}.`;
      light("state", found.source);
      for (const { event, from, to } of found.witness) {
        if (!calm()) await pause(420);
        if (mine !== turn) return;
        path.append(el("li", "", event.replace("()", "")));
        light("edge", `${from}>${to}`);
        light("state", to);
      }
    } catch (error) {
      if (mine === turn) says.textContent = error.message;
    }
  }
  steps.addEventListener("click", (event) => {
    const step = event.target.closest("button")?.dataset.step;
    if (step) search(step);
  });
  steps.hidden = false;
}

/* ---------- The recorded run ---------- */

export function recording(root) {
  if (!supported()) return;
  const inputs = root.querySelector("[data-inputs]");
  const says = root.querySelector("[data-says]");
  let turn = 0;

  async function record(input) {
    const mine = ++turn;
    press(inputs, (node) => node.dataset.input === input);
    root.querySelector("[data-shown]").textContent = input;
    says.textContent = busy();
    try {
      const result = await tessera(["explain", "--run", "day1.tes", "-", "--source", "--json"], { "day1.tes": DAY1 }, input);
      if (mine !== turn) return;
      const { observed } = JSON.parse(result.stdout);
      const attempts = new Map(observed.attempts.map((attempt) => [attempt.work, attempt]));
      const selected = observed.static_work.filter((work) => work.selected);
      // Attempts arrive in the order they ran. That order is the x axis,
      // because these recordings have no clock.
      const steps = new Map();
      observed.attempts.forEach((attempt, i) => {
        const work = selected.find((item) => item.id === attempt.work);
        if (work) steps.set(work.operations[0], { attempt, at: i + 1 });
      });
      for (const row of root.querySelectorAll("[data-ops]")) {
        const [first, last] = row.dataset.ops.split("-").map(Number);
        const ran = [...steps].filter(([op]) => op >= first && op <= last).map(([, step]) => step);
        const failed = ran.find(({ attempt }) => attempt.failed);
        const bar = row.querySelector("i");
        row.className = !ran.length ? "is-skipped" : failed ? "is-failed" : "is-ok";
        if (ran.length) {
          bar.style.setProperty("--at", ran[0].at);
          bar.style.setProperty("--len", ran.at(-1).at - ran[0].at + 1);
        } else bar.removeAttribute("style");
        // Lines in this report count from zero.
        const line = failed?.attempt.sources[0]?.location.line;
        row.querySelector("em").textContent = !ran.length
          ? "not reached"
          : !failed
            ? "ok"
            : "group" in row.dataset
              ? "failed"
              : failed.attempt.outcome + (line === undefined ? "" : `, line ${line + 1}`);
      }
      const { complete, dropped } = observed.summary;
      says.textContent =
        `${attempts.size} of ${selected.length} operations started. ` +
        (complete && dropped.value === "0" ? "Recording complete, nothing dropped." : "This recording is incomplete.");
    } catch (error) {
      if (mine === turn) says.textContent = error.message;
    }
  }
  inputs.addEventListener("click", (event) => {
    const input = event.target.closest("button")?.dataset.input;
    if (input) record(input);
  });
  inputs.hidden = false;
}
