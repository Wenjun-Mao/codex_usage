// Independent accounting for this tiny, deliberately closed set of fixtures.
// Never use an application aggregate or an exported total to predict another.
import assert from "node:assert/strict";

const day = timezone => new Intl.DateTimeFormat("en-CA", {
  timeZone: timezone, year: "numeric", month: "2-digit", day: "2-digit",
});

export function readFacts(db, timezone) {
  const format = day(timezone);
  const rows = db.prepare(
    "SELECT e.timestamp, e.task_id, e.usage_role, p.project_key, p.label, m.model_key, " +
    "e.input_tokens, e.cached_input_tokens, e.output_tokens, e.reasoning_output_tokens " +
    "FROM ledger_usage_events e JOIN ledger_contexts c USING (context_id) " +
    "JOIN ledger_projects p USING (project_id) JOIN ledger_models m USING (model_id) ORDER BY event_id"
  ).all().map(row => ({ ...row, date: format.format(Date.parse(row.timestamp)) }));
  const projects = db.prepare(
    "SELECT project_key, label AS project_label, COUNT(*) AS task_count FROM ledger_projects " +
    "JOIN ledger_tasks USING (project_id) GROUP BY project_id ORDER BY lower(label), project_key"
  ).all().map(row => ({ ...row, project_aliases: [] }));
  const revision = Number(db.prepare("SELECT value FROM ledger_meta WHERE key='ledger_revision'").get().value);
  return { rows, projects, timezone, revision };
}

// Fixture rates in milli-dollars per million, separate from the collector's
// price book. Integer sums avoid inheriting floating-point accumulation order.
const rates = {
  "gpt-5.4": [2500, 250, 15000],
  "gpt-5.4-mini": [750, 75, 4500],
  "gpt-5.3-codex": [1750, 175, 14000],
  "gpt-5.5": [5000, 500, 30000],
  "gpt-6-astra": [10000, 1000, 50000, "2026-09-04"],
  "gpt-6-sol": [2000, 200, 10000, "2026-09-22"],
  "gpt-6-luna": [100, 10, 500, "2026-09-22"],
  "gpt-6.1-sol": [2000, 100, 10000, "2026-09-29"],
  "gpt-6.2-sol": [2000, 100, 10000, "2026-11-17"],
  "gpt-6.2-astra": [8000, 400, 40000, "2026-11-17"],
  "gpt-6.3-astra": [8000, 400, 40000, "2026-12-11"],
};

function nanos(row) {
  const [ordinary, read, output, start] = rates[row.model_key] ?? [];
  if (!ordinary || (start && row.timestamp.slice(0, 10) < start)) return null;
  const long = start && row.input_tokens > 272000;
  return ((row.input_tokens - row.cached_input_tokens) * ordinary + row.cached_input_tokens * read)
    * (long ? 2 : 1) + row.output_tokens * output * (long ? 1.5 : 1);
}

function interval({ range, start_date, end_date }, today) {
  switch (range) {
    case "all": return ["", "9999-12-31"];
    case "custom": return [start_date, end_date];
    case "today": return [today, today];
    case "month": {
      // These are local date labels. Day zero of the next month is the inclusive end.
      const [year, month] = today.split("-").map(Number);
      const end = new Date(Date.UTC(year, month, 0)).toISOString().slice(0, 10);
      return [today.slice(0, 8) + "01", end];
    }
    case "30d":
    case "": return [new Date(Date.parse(today) - 29 * 86400000).toISOString().slice(0, 10), today];
    default: throw Error("missing selection contract");
  }
}

const columns = "date,agent_id,agent_label,role,root_task_id,project_keys,project_labels," +
  "input_tokens,cached_input_tokens,output_tokens,reasoning_tokens,total_tokens,responses";

function agents(rows) {
  const groups = new Map();
  for (const row of rows) {
    const { date, task_id: task, usage_role, project_key: key, label } = row;
    const role = usage_role === "root" ? "Root" : "Subagent";
    const id = [date, task, role + " " + task.slice(0, 8), role, key + "root", key, label].join(",");
    const values = groups.get(id) ?? [0, 0, 0, 0, 0, 0];
    const { input_tokens: input, cached_input_tokens: read, output_tokens: output, reasoning_output_tokens: reasoning } = row;
    groups.set(id, [input, read, output, reasoning, input + output, 1].map((v, i) => values[i] + v));
  }
  return Array.from(groups, ([id, cells]) => id + "," + cells.join(",")).sort();
}

const display = n => n.toLocaleString("en-US");
export function checkFacts(facts, selection, result, name, now = new Date()) {
  const [start, end] = interval(selection, day(facts.timezone).format(now));
  const keys = [].concat(selection.project_key ?? []).map(s => s.trim());
  const rows = facts.rows.filter(row => row.date >= start && row.date <= end &&
    (!keys.length || keys.includes(row.project_key)));
  if ("csv" in result) {
    const filename = start ? start + "_" + end : "all-time";
    assert.equal(result.filename, "codex-usage-agent-activity-" + filename + ".csv", name);
    const [header, ...lines] = result.csv.split("\n");
    assert.equal(header, columns, name);
    assert.equal(lines.pop(), "", name);
    assert.equal(result.row_count, lines.length, name);
    assert.deepEqual(lines.sort(), agents(rows), name);
    return;
  }

  const kpis = result.kpis.text;
  let total = 0, cached = 0, excluded = 0, cost = 0;
  for (const row of rows) {
    const tokens = row.input_tokens + row.output_tokens;
    total += tokens;
    cached += row.cached_input_tokens;
    const charge = nanos(row);
    if (charge == null) excluded += tokens;
    else cost += charge;
  }
  const amount = total && total === excluded ? "Unpriced" : cost > 0 && cost < 1e7 ?
    "<$0.01" : "$" + (cost / 1e9).toFixed(2);
  assert.equal(result.envelope.ledger_revision, facts.revision, name);
  assert.deepEqual(kpis.slice(0, 9), ["Total", "Tokens", display(total), display(rows.length),
    "usage", "events", "API-Equivalent", "Cost", amount], name);
  assert.ok(kpis.includes("cached") && kpis.includes("API-Excluded"), name);
  const hit = kpis.indexOf("cached"), api = kpis.indexOf("API-Excluded");
  assert.deepEqual(kpis.slice(hit - 1, hit + 4), [display(cached), "cached", "/",
    display(rows.reduce((n,r)=>n+r.input_tokens,0)), "input"], name);
  assert.deepEqual(kpis.slice(api, api + 3), ["API-Excluded", "Tokens", display(excluded)], name);
  const dates = [...new Set(rows.map(row => row.date))].sort();
  const values = dates.flatMap(date => {
    const group = rows.filter(row => row.date === date);
    const sum = key => group.reduce((n, row) => n + row[key], 0);
    const input = sum("input_tokens"), output = sum("output_tokens");
    return [date, ...[input + output, input, sum("cached_input_tokens"), output,
      sum("reasoning_output_tokens"), group.length, new Set(group.map(r => r.project_key)).size,
      new Set(group.filter(r => r.usage_role === "subagent").map(r => r.task_id)).size].map(display)];
  });
  const activity = result["agent-activity"].text;
  assert.ok(activity.includes("Subagents"), name);
  assert.deepEqual(activity.slice(activity.indexOf("Subagents") + 1), values, name);
}
