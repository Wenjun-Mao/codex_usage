import assert from "node:assert/strict";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { Audit, canon } from "./compare.mjs";
import { agentName, profiles } from "./profiles.mjs";
import { checkFacts } from "./expected.mjs";
import { comparison } from "./seed.mjs";
import { checkExport, checkOverview, checkProjects, checkStyles } from "./ranking.mjs";

process.umask(0o077);

const day = (start_date, end_date = start_date) => ({ range: "custom", start_date, end_date });
const fold = day("2026-11-01");
const spring = day("2026-03-08");
const season = day("2026-09-01", "2026-12-14");
const deferred = { ...fold, allowance_history: "deferred" };

function commands(audit, name, pair, kind, test) {
  if (!pair) return;
  const actions = pair.map(d => d.links.find(l => l.kind === kind && test(l.a.state ?? l.a))?.a);
  if (actions.some(a => !a)) {
    audit.check(name + " missing " + kind + " link", false);
    return;
  }
  const state = a => canon({ ...a, scope: null });
  audit.check(name + " linked states", state(actions[0]) === state(actions[1]));
  return actions;
}

function parameters(kind, action) {
  if (kind === "speed") return {
    speed_granularity: action.granularity,
    speed_window_start: action.windowStart,
    speed_window_scope: action.scope,
  };
  return { [kind + "_action"]: JSON.stringify(action) };
}

async function exercise(audit, scenario, query, facts, advance) {
  async function request(name, route, params, expected = 200) {
    // Replay via both issued links. The equality check tests cache stability;
    // neither reply is the expected value for the accounting assertions.
    const responses = [await query(route, params[0]), await query(route, params[1])];
    const [a, b] = responses.map(r => r.body);
    const statuses = responses.map(r => r.status);
    const accepted = statuses.every(s => s === 200);
    if (!accepted || expected !== 200) {
      const errorCode = expected === 409 ? name.split(" ")[0] + "_scope_expired" : undefined;
      const good = responses.every(({ status, body }) => status === expected && body.code === errorCode &&
        typeof body.error === "string" && body.error.length > 0 && !body.html && !body.csv) &&
        canon(a) === canon(b);
      if (!good) audit.check(name + " expected " + expected + " got " + statuses + " codes " +
        [a.code, b.code].join(","), false);
      if (!accepted) return;
    }
    if (route === "report") {
      if (scenario === "ranking" && name === "ranking") checkStyles(a, b);
      const pair = audit.report(name, a, b);
      for (const [i, doc] of pair.entries()) checkFacts(facts(), params[i], doc.parts, name);
      if (["fold", "ranking"].includes(name)) {
        assert.equal(a.cache_hit, false, name + " first read");
        assert.equal(b.cache_hit, true, name + " replay");
      }
      return pair;
    }
    if (route === "agent-activity") {
      audit.activity(name, a, b);
      for (const [i, data] of [a, b].entries()) checkFacts(facts(), params[i], data, name);
    } else {
      audit.compare(name, { [route]: a }, { [route]: b });
      assert.deepEqual(a.projects, facts().projects);
    }
    return [a, b];
  }
  async function selection(name, q) {
    const csv = await request(name + " export", "agent-activity", [q, q]);
    if (scenario === "ranking") checkExport(csv);
    // Independent half-open day totals. No field in this synthetic CSV contains a comma.
    if (scenario === "mixed" && ["fold", "spring"].includes(name) && csv) {
      const hours = name === "fold" ? 25 : 23;
      const expected = 1500 * hours + hours * (hours - 1) + 17 + (hours === 25 ? 2 + 902 + 473 : 0);
      for (const { csv: data } of csv) {
        const rows = data.trimEnd().split(/\r?\n/).map(row => row.split(","));
        const index = rows.shift().indexOf("total_tokens");
        audit.check(name + " expected day total", rows.reduce((n, row) => n + Number(row[index]), 0) === expected);
      }
    }
    return request(name, "report", [q, q]);
  }
  const follow = (name, pair, kind, test, q = fold) => {
    const actions = commands(audit, name, pair, kind, test);
    if (actions) return request(name, "report", actions.map(a => ({ ...q, ...parameters(kind, a) })));
  };
  await request("inventory", "projects", [{}, {}]);
  if (scenario === "ranking") {
    const q = day(comparison.date);
    const overview = await selection("ranking", q);
    checkOverview(overview);
    const cost = await follow("project-cost", overview, "breakdown", s => s.view === "project", q);
    for (const unit of ["cost", "tokens", "credits"]) {
      const chart = unit === "cost" ? cost
        : await follow("project-" + unit, cost, "breakdown", s => s.metric === unit, q);
      const other = await follow("other-" + unit, chart, "breakdown", s => s.detail === "other", q);
      checkProjects(chart, unit, other);
    }
    return;
  }
  const base = await selection("fold", fold);
  if (scenario === "empty") return;
  const many = await selection("season", season);
  const short = await selection("spring", spring);
  const start = await selection("deferred", deferred);
  const open = await follow("History", start, "allowance", () => true, deferred);
  if (["weekly", "partial", "history"].includes(scenario)) {
    const details = await follow("Details", open, "allowance", s => s.kind === "periods" && s.index === 0);
    await follow("oldest", details, "allowance", s => s.capture_order === "oldest");
    await follow("captures-2", details, "allowance", s => s.capture_page === 1);
    const next = await follow("periods-2", open, "allowance", s => s.period_page === 1);
    await follow("older-details", next, "allowance", s => s.kind === "periods");
    if (scenario !== "weekly") await follow("diagnostic", open, "allowance", s => s.kind === "uncertain");
    await follow("history-filter", open, "allowance", s => s.kind === "periods",
      { ...spring, project_key: "b", allowance_history: "requested" });
    await follow("readings", base, "breakdown", s => s.detail.startsWith("readings:"));
    await follow("balance", base, "breakdown", s => s.overlay === "balance");
    await follow("hourly-speed", base, "speed", s => s.granularity === "hourly");
    if (scenario !== "weekly") {
      await follow("daily-speed", many, "speed", s => s.granularity === "daily" && s.windowStart !== season.start_date, season);
    }
  }
  if (scenario === "partial" || scenario === "weekly") return;

  for (const [name, q] of Object.entries({
    tiny: { ...fold, project_key: "tiny" }, micro: { ...fold, project_key: "micro" },
    unknown: { ...fold, project_key: "future" },
    review: { ...fold, project_key: "review" }, multi: { ...fold, project_key: ["b", "a", "a"] },
    padded: { ...fold, project_key: " a " }, none: { ...fold, project_key: "absent" },
    night: { ...fold, theme: "night" }, crossYear: day("2025-12-31", "2026-01-02"),
    all: { range: "all" }, month: { range: "month" }, recent: { range: "30d" }, today: { range: "today" },
    blankRange: { range: "" }, blankTheme: { ...fold, theme: "" },
  })) await selection(name, q);
  await follow("project-view", base, "breakdown", s => s.view === "project");
  await follow("project", base, "breakdown", s => s.project === "b");
  await follow("group", base, "breakdown", s => s.group === "project");
  await follow("credits", base, "breakdown", s => s.metric === "credits");
  await follow("tokens", base, "breakdown", s => s.metric === "tokens");
  await follow("day-detail", many, "breakdown", s => s.detail === "day:2026-11-01", season);
  for (const [name, source, q, hours] of [["fall", base, fold, 25], ["march", short, spring, 23]]) {
    const hourly = await follow(name + "-hourly", source, "breakdown", s => s.grain === "hourly" && !s.detail, q);
    if (!hourly) continue;
    for (const d of hourly) {
      const bins = new Set(d.links.map(l => l.a.state?.detail).filter(s => s?.startsWith("hour:")));
      audit.check(name + " " + hours + " bins", bins.size === hours);
    }
    await follow(name + "-daily", hourly, "breakdown", s => s.grain === "daily", q);
    if (hours === 25) for (const h of ["05", "06"]) {
      await follow("fold-" + h, hourly, "breakdown", s => s.detail.startsWith("hour:2026-11-01T" + h + ":"), q);
    }
  }

  for (const [name, q] of Object.entries({
    invalidDay: day("2026-02-29"), reversed: day("2026-11-02", "2026-11-01"),
    future: day("2999-01-01"), missing: { range: "custom", end_date: "2026-01-01" },
    extra: { ...fold, range: "all" },
  })) for (const route of ["report", "agent-activity"]) await request(name + " " + route, route, [q, q], 400);

  const badSpeed = { ...fold, speed_granularity: "minute" };
  await request("bad-speed", "report", [badSpeed, badSpeed], 400);
  if (base) {
    const speed = base.map(d => d.links.find(l => l.kind === "speed")?.a);
    if (speed.every(Boolean)) {
      await request("bad-speed-day", "report", speed.map(a => ({
        ...fold, ...parameters("speed", a), speed_window_start: "2026-02-31",
      })), 400);
      // A stale speed window falls back rather than expiring the whole report.
      await request("speed-fallback", "report", speed.map(a => ({
        ...fold, ...parameters("speed", a), speed_window_scope: "0".repeat(64),
      })));
    }
  }
  for (const kind of ["breakdown", "allowance"]) {
    const chart = kind === "breakdown";
    const actions = commands(audit, kind, chart ? base : start, kind, s => !chart || s.metric === "tokens");
    if (!actions) continue;
    const q = kind === "breakdown" ? fold : deferred;
    const check = (name, change, expected) => request(kind + " " + name, "report",
      actions.map(a => ({ ...q, ...change(a) })), expected);
    await check("invented-scope", a => parameters(kind, { ...a, scope: "0".repeat(64) }), 400);
    await check("tamper", a => parameters(kind, { ...a, state: { ...a.state, extra: 1 } }), 400);
    const change = chart ? { day: "2026-10-31" } : { period_page: 77 };
    await check("unissued", a => parameters(kind, { ...a, state: { ...a.state, ...change } }), 400);
    await check("bad-json", () => ({ [kind + "_action"]: "{" }), 400);
    await check("filter", a => ({ ...parameters(kind, a), project_key: "tiny" }), 409);
    await check("different-day", a => ({ ...parameters(kind, a), ...spring }), 409);
    await check("theme", a => ({ ...parameters(kind, a), theme: "night" }), chart ? 200 : 409);
  }
  advance();
  for (const [kind, pair, q] of [["allowance", start, deferred], ["breakdown", base, fold]]) {
    const actions = commands(audit, "stale", pair, kind, () => true);
    if (actions) await request(kind + " stale", "report", actions.map(a => ({ ...q, ...parameters(kind, a) })), 409);
  }
  const updated = await selection("after-edit", { ...fold, project_key: "tiny" });
  if (updated) for (const d of updated) {
    audit.check("new revision and corrected totals", d.parts.envelope.ledger_revision === 74
      && d.parts.kpis.text[2] === "2");
  }
}

const args = process.argv.slice(2);
const scenarios = ["mixed", "history", "partial", "weekly", "empty", "ranking"];
const selected = args.filter(s => s !== "--verbose" && s !== "--packaged");
if (selected.some(s => !scenarios.includes(s))) throw Error("expected one of " + scenarios);
const repo = resolve(import.meta.dirname, "../../..");
const target = `${process.platform}-${process.arch}`;
const proof = join(repo, "output/qualification/package-" + target);
let packaged;
if (args.includes("--packaged")) {
  assert.ok(["darwin-arm64", "win32-x64"].includes(target), "unsupported package platform");
  rmSync(join(proof, "native-reports.json"), { force: true });
  assert.equal(selected.length, 0, "a package requires all scenarios");
  const { collector_sha256: pin, target: platform } = JSON.parse(readFileSync(join(proof, "native-runtime.json")));
  assert.equal(platform, target);
  assert.match(pin, /^[a-f0-9]{64}$/);
  packaged = { pin, file: join(repo, "extensions/vscode/bin", target, agentName) };
}
const results = {};
for (const scenario of selected.length ? selected : scenarios) {
  const audit = new Audit(args.includes("--verbose"));
  await profiles(scenario, "America/Toronto", (...args) => exercise(audit, scenario, ...args), packaged);
  audit.finish();
  const { cases, reports, commands, exports, failed, calendar } = audit;
  results[scenario] = { cases, reports, commands, exports, failed, calendar };
  if (audit.failed) process.exitCode = 1;
}
if (packaged && !process.exitCode) {
  const record = { schema: 2, contract: "ledger-facts+replay", collector_sha256: packaged.pin, scenarios: results };
  writeFileSync(join(proof, "native-reports.json"), canon(record) + "\n", { mode: 0o600 });
}
