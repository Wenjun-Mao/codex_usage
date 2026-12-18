import assert from "node:assert/strict";
import test from "node:test";
import { Audit, inspect } from "./compare.mjs";

function sample(digit, target = "cost") {
  const scope = digit.repeat(64);
  const state = { metric: "cost" };
  const action = { scope, state: { metric: target } };
  const href = "command:codexUsage.navigateBreakdown?" + encodeURIComponent(JSON.stringify([action]));
  return {
    status: { ledger_revision: 7 },
    breakdown_navigation: { scope, state, actions: [{ scope, state }] },
    allowance_navigation: { scope: "a".repeat(64), actions: [] },
    speed_navigation: { scope: "b".repeat(64) },
    html: `<section class="usage-breakdown" data-scope="${scope}" data-state='${JSON.stringify(state)}'>
        <a href="${href}" aria-label="Cost">Cost &amp; usage</a>
        <p>Selected range totals: $0.000002</p></section>`,
  };
}

test("scope identity is per response, but rendered actions must be issued", () => {
  const a = inspect(sample("1"));
  const b = inspect(sample("2"));
  assert.deepEqual(a.errors, []);
  assert.deepEqual(a.parts, b.parts);
  assert.equal(a.links.length, 1);
  assert.equal(a.parts.totals[0], "Selected range totals: $0.000002");
  assert.match(inspect(sample("2", "tokens")).errors[0], /unbound/);
  const wrong = sample("3");
  wrong.html = sample("4").html;
  assert.ok(inspect(wrong).errors.length);
});

test("equivalent text survives inline wrappers; precision and accessibility do not disappear", () => {
  const a = sample("1");
  const section = html => inspect({ ...a, html }).parts["usage-breakdown"];
  const original = section(a.html);
  assert.deepEqual(section(a.html.replace("&amp; usage", "&#38; <em>usage</em>")).text, original.text);
  assert.notDeepEqual(section(a.html.replace("$0.000002", "$0.0000025")).text, original.text);
  assert.notDeepEqual(section(a.html.replace('aria-label="Cost"', 'aria-label="Tokens"')).aria, original.aria);
});

test("CSV comparison detects even a line-ending change", t => {
  t.mock.method(console, "log", () => { });
  const audit = new Audit();
  const a = { filename: "fixture.csv", csv: "date,total\r\n", row_count: 0 };
  audit.activity("same", a, a);
  assert.equal(audit.failed, 0);
  audit.activity("newline", a, { ...a, csv: a.csv.replace("\r", "") });
  assert.equal(audit.failed, 1);
});
