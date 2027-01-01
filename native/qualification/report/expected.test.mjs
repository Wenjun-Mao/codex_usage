import assert from "node:assert/strict";
import test from "node:test";
import { checkFacts } from "./expected.mjs";

const date = "2026-11-01";
const facts = {
  revision: 17, timezone: "America/Toronto",
  rows: [{
    date, timestamp: "2026-11-01T05:30:00Z", task_id: "proot", project_key: "p", label: "Project",
    model_key: "gpt-5.4", usage_role: "root", input_tokens: 100000, cached_input_tokens: 20000,
    output_tokens: 1000, reasoning_output_tokens: 12,
  }],
};
const report = {
  envelope: { ledger_revision: 17 },
  kpis: { text: "Total Tokens 101,000 1 usage events API-Equivalent Cost $0.22 20,000 cached / 100,000 input API-Excluded Tokens 0".split(" ") },
  "agent-activity": { text: "Subagents 2026-11-01 101,000 100,000 20,000 1,000 12 1 1 0".split(" ") },
};
const header = "date,agent_id,agent_label,role,root_task_id,project_keys,project_labels," +
  "input_tokens,cached_input_tokens,output_tokens,reasoning_tokens,total_tokens,responses\n";
const row = "2026-11-01,proot,Root proot,Root,proot,p,Project,100000,20000,1000,12,101000,1\n";
const csv = body => ({ filename: "codex-usage-agent-activity-all-time.csv", csv: header + body,
  row_count: body.split("\n").length - 1 });
const check = result => checkFacts(facts, { range: "all" }, result, "independent check");

test("agreement between two identical but wrong reports is insufficient", () => {
  check(report);
  for (const [section, index, value] of [
    ["kpis", 2, "121,000"], ["kpis", 8, "$0.27"], ["kpis", 9, "0"], ["kpis", 12, "120,000"], ["kpis", 15, "Dollars"], ["kpis", 16, "101,000"],
    ["agent-activity", 1, "2026-11-02"], ["agent-activity", 8, "0"], ["agent-activity", 6, "0"],
  ]) {
    const wrong = structuredClone(report);
    wrong[section].text[index] = value;
    assert.throws(() => check(wrong), assert.AssertionError);
  }
  assert.throws(() => check({ ...report, envelope: { ledger_revision: 16 } }), assert.AssertionError);
});

test("identical CSV totals do not excuse rewritten role, project or duplicate rows", () => {
  check(csv(row));
  for (const bad of ["", row + row, row.replace(",Root,", ",Subagent,"),
    row.replace(",p,", ",other,"), row.replace(",12,", ",13,"), row.replace("11-01", "10-31")]) {
    assert.throws(() => check(csv(bad)), assert.AssertionError);
  }
  assert.throws(() => check({ ...csv(row), row_count: 0 }), assert.AssertionError);
});

test("month exports cover the complete local calendar month even on day one", () => {
  const closed = (at, start, end, body = "") => checkFacts(facts, { range: "month" }, {
    ...csv(body), filename: "codex-usage-agent-activity-" + start + "_" + end + ".csv",
  }, "local month", new Date(at));
  closed("2027-01-01T03:01:35Z", "2026-12-01", "2026-12-31");
  closed("2027-01-01T05:00:00Z", "2027-01-01", "2027-01-31");
  closed("2026-11-14T06:00:00Z", "2026-11-01", "2026-11-30", row);
  closed("2028-02-02T00:00:00Z", "2028-02-01", "2028-02-29");
  closed("2027-02-02T00:00:00Z", "2027-02-01", "2027-02-28");
  assert.throws(() => closed("2027-01-01T05:00:00Z", "2027-01-01", "2027-01-01"), assert.AssertionError);
  assert.throws(() => closed("2027-01-01T03:01:35Z", "2027-01-01", "2027-01-31"), assert.AssertionError);
});
