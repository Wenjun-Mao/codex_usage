// The reference and collector once agreed on a token-selected cost chart.
// Expected membership is handwritten, never sorted from either response.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { comparison } from "./seed.mjs";

const { expected } = comparison;

// The generic report comparator skips stylesheets. Tie both actual documents
// to the rules exercised by the script-disabled interaction tests.
export function checkStyles(...reports) {
  const css = readFileSync(new URL("../../crates/dashboard/styles/comparison.css", import.meta.url), "utf8").trim();
  assert.ok(css.includes("data-comparison-metric"));
  for (const { html } of reports) {
    const styles = [...html.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)];
    assert.ok(styles.some(match => match[1].includes(css)), "missing verified comparison rules");
  }
}

export function checkExport(pair) {
  assert.equal(pair?.length, 2);
  for (const { csv } of pair) {
    // Only this fixture: identifiers are plain ASCII and contain no CSV delimiters.
    const [header, ...rows] = csv.trimEnd().split(/\r?\n/).map(line => line.split(","));
    const agents = new Map(comparison.events.map(([key, , input, cached, output, role]) =>
      [key + role, [key, input, cached, output, role]]));
    assert.equal(rows.length, agents.size);
    const sums = new Map();
    for (const row of rows) {
      const get = field => row[header.indexOf(field)];
      const id = get("agent_id");
      assert.ok(agents.has(id), "unknown or duplicate fixture agent");
      const [key, input, cached, output, role] = agents.get(id);
      agents.delete(id);
      assert.deepEqual(["date", "root_task_id", "role", "project_keys", "project_labels"].map(get),
        [comparison.date, key + "root", role === "root" ? "Root" : "Subagent", key, key]);
      assert.deepEqual(["input_tokens", "cached_input_tokens", "output_tokens", "total_tokens",
        "responses"].map(get), [input, cached, output, input + output, 1].map(String));
      const count = Number(get("total_tokens"));
      sums.set(key, (sums.get(key) ?? 0) + count);
    }
    assert.equal(agents.size, 0);
    assert.equal(sums.size, 13);
    assert.equal([...sums.values()].reduce((a, b) => a + b, 0), expected.total_tokens);
    for (const key of expected.tokens) assert.equal(sums.get(key), key === "Render" ? 15000 : 100000);
  }
}

export function checkOverview(pair) {
  assert.equal(pair?.length, 2);
  for (const { parts } of pair) {
    const attrs = parts["project-breakdown"].attrs.map(([, row]) => row);
    for (const metric of ["cost", "tokens"]) {
      const start = attrs.findIndex(row => row["data-comparison-metric"] === metric);
      assert.ok(start >= 0);
      const end = attrs.findIndex((row, i) => i > start && row.class === "model-legend");
      assert.ok(end > start);
      const keys = attrs.slice(start, end).map(row => row["data-project-key"]).filter(Boolean);
      assert.deepEqual(keys, expected[metric].slice(0, 12));
    }
    const details = parts["project-details"].text;
    assert.deepEqual(details.filter(s => expected.tokens.includes(s)), expected.tokens);
    assert.deepEqual(parts["project-economics"].text.filter(s => expected.tokens.includes(s)), expected.tokens);
    const costs = details.filter(s => /^\$\d+\.\d{4}$/.test(s));
    assert.deepEqual(costs, expected.tokens.map(key => "$" + expected.project_usd[key]));
    assert.equal(costs.reduce((total, s) => total + Number(s.slice(1)), 0).toFixed(4), expected.total_usd);
    const total = expected.total_tokens.toLocaleString("en-US");
    assert.deepEqual(parts.kpis.text.slice(0, 9),
      ["Total", "Tokens", total, "15", "usage", "events", "API-Equivalent", "Cost", "$1.12"]);
    assert.deepEqual(parts["agent-activity"].text.slice(-9),
      [comparison.date, total, "1,107,800", "1,100,000", "107,200", "35,733", "15", "13", "2"]);
    const sums = [total, "1,107,800", "1,100,000", "0", "107,200", "$" + expected.total_usd, "28.1", "0", "0"];
    assert.deepEqual(parts["daily-details"].text.slice(-10), [comparison.date, ...sums]);
    assert.deepEqual(parts["hourly-details"].text.slice(-11), [comparison.date, "07:00", ...sums]);
  }
}

export function checkProjects(pair, unit, other) {
  assert.equal(pair?.length, 2);
  assert.equal(other?.length, 2);
  // Render: $0.4400 / 11 credits; Library04: $0.4395 / 11.0361 credits.
  // Both round to $0.44, but the raw leaders differ for all three metrics.
  const order = expected[unit];
  const top = order.slice(0, 10);
  for (const [index, doc] of pair.entries()) {
    const chart = doc.parts["usage-breakdown"];
    const amount = { tokens: "215 K", cost: "$0.02", credits: "0.52" }[unit];
    assert.ok(chart.text.join(" ").includes("Other " + amount + " "));
    const labels = chart.text.slice(0, chart.text.indexOf("Other"));
    assert.deepEqual(labels.filter(s => expected.tokens.includes(s)), top);
    // Only the rank rows, not the detail table's extra navigation links.
    const actions = chart.attrs.flatMap(([, row], i, attrs) => {
      if (row.class !== "ub-rank") return [];
      const [, next] = attrs[i + 1];
      if (!next.href) return [];
      return [JSON.parse(next.href.split("?")[1])[0].state];
    });
    const overflow = actions.pop();
    assert.equal(overflow?.detail, "other");
    assert.equal(overflow.metric, unit);
    assert.deepEqual(actions.map(state => state.project), top);
    assert.ok(actions.every(state => state.metric === unit && state.view === "time"));
    const detail = other[index].parts["usage-breakdown"].text.join(" ")
      .split("every retained project")[1].split("All selected-range")[0];
    const members = detail.split(" ").filter(s => order.includes(s));
    assert.deepEqual(members.sort(), order.slice(10).sort());
  }
}
