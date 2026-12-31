import { parse } from "parse5";
import { sha } from "./profiles.mjs";

export function canon(value) {
  return JSON.stringify(value, (_, item) => {
    if (!item || Array.isArray(item) || typeof item !== "object") return item;
    return Object.fromEntries(Object.keys(item).sort().map(key => [key, item[key]]));
  });
}

function normalize(value, scopes) {
  return JSON.parse(JSON.stringify(value, (k, v) => k === "scope" && scopes.has(v) ? scopes.get(v) : v));
}

export function inspect(body) {
  const { html, elapsed_seconds, cache_hit, report_scope, ...envelope } = body;
  const scopes = new Map();
  const actions = {};
  const errors = [];
  const links = [];
  for (const kind of ["breakdown", "allowance", "speed"]) {
    const nav = body[kind + "_navigation"];
    if (!nav) {
      errors.push(kind + " missing navigation");
      continue;
    }
    if (!/^[a-f0-9]{64}$/.test(nav.scope) || scopes.has(nav.scope)) errors.push(kind + " scope");
    scopes.set(nav.scope, kind);
    actions[kind] = new Set();
    for (const a of nav.actions ?? []) {
      if (a.scope !== nav.scope) errors.push(kind + " action scope");
      actions[kind].add(canon(a));
    }
  }
  function link(href) {
    const [cmd, encoded, extra] = href.split("?");
    if (!cmd.startsWith("command:") || href === "command:codexUsage.captureNow") return href;
    let args;
    try {
      args = JSON.parse(decodeURIComponent(encoded));
    } catch {
      errors.push("malformed command");
      return href;
    }
    if (!Array.isArray(args) || args.length !== 1 || extra !== undefined || !args[0]) {
      errors.push("invalid command arguments");
      return href;
    }
    const a = args[0];
    const kind = scopes.get(a?.scope);
    const names = { speed: "Speed", breakdown: "Breakdown", allowance: "AllowanceHistory" };
    if (!kind || cmd !== "command:codexUsage.navigate" + names[kind]
      || (kind !== "speed" && !actions[kind].has(canon(a)))) errors.push(cmd + " unbound");
    if (kind === "speed" && (!["daily", "hourly"].includes(a.granularity)
      || !/^\d{4}-\d{2}-\d{2}$/.test(a.windowStart))) errors.push("bad speed action");
    links.push({ kind, a });
    return cmd + "?" + canon(normalize(args, scopes));
  }
  const sections = Object.create(null), tree = [], controls = [];
  function walk(node, section = "document") {
    if (node.tagName === "script") errors.push("unexpected script");
    if (node.tagName === "style") return;
    if (node.tagName === "section") {
      const row = Object.fromEntries(node.attrs.map(a => [a.name, a.value]));
      section = row["data-report-section"] ?? row.class?.split(" ").at(-1) ?? section;
    }
    const { text, aria, attrs } = sections[section] ??= { text: [], aria: [], attrs: [] };
    if (node.nodeName === "#text") {
      const s = node.value.replace(/\s+/gu, " ").trim();
      if (s) text.push(s);
      return;
    }
    if (node.tagName) {
      tree.push(node.tagName);
      const row = Object.create(null);
      for (const { name, value, prefix } of node.attrs) {
        const key = prefix ? prefix + ":" + name : name;
        row[key] = name === "href" ? link(value) : value;
        if (name === "data-scope") {
          if (!scopes.has(value)) errors.push("unknown data scope");
          row[key] = scopes.get(value);
        }
        if (name === "data-state") {
          row[key] = JSON.parse(value);
          if (canon(row[key]) !== canon(body.breakdown_navigation?.state)) errors.push("chart state");
        }
        if (name === "style") row[key] = value.replace(/(\d+)\.0+(?=%)/g, "$1");
        if (/^[xy][12]$/.test(name) && /^-?\d+(\.\d+)?$/.test(value)) row[key] = Number(value);
        if (/^(aria-|title$|alt$|role$)/.test(name)) aria.push([name, value]);
        if (name === "href") controls.push(row[key]);
      }
      attrs.push([node.tagName, row]);
    }
    for (const child of node.childNodes ?? []) walk(child, section);
    if (node.tagName) tree.push("/" + node.tagName);
  }
  walk(parse(html));
  const normalized = normalize(envelope, scopes);
  const age = normalized.status.plan_allowance?.probe_age_seconds;
  if (age != null) delete normalized.status.plan_allowance.probe_age_seconds;
  const totals = sections["usage-breakdown"]?.text.filter(s => s.startsWith("Selected range totals:"));
  // Preserve node boundaries in attrs/tree, but do not turn an inline <time>
  // around an otherwise identical date into a change to the displayed words.
  for (const part of Object.values(sections)) part.text = part.text.join(" ").split(" ");
  return { parts: { ...sections, tree, controls, envelope: normalized, totals }, errors, links, age, report_scope };
}

function first(a, b, path = "") {
  if (a === b) return;
  if (a && b && typeof a === "object" && typeof b === "object" && Array.isArray(a) === Array.isArray(b)) {
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) {
      const diff = first(a[k], b[k], path + "." + k);
      if (diff) return diff;
    }
    return;
  }
  const short = x => path.endsWith(".sha256") ? x.slice(0, 16)
    : String(canon(x)).replace(/[0-9a-f]{32,}/g, "[id]").slice(0, 125);
  return path + " " + short(a) + " -> " + short(b);
}

export class Audit {
  failed = 0;
  cases = 0;
  mismatches = new Map();
  reports = 0;
  commands = 0;
  calendar = {};
  exports = 0;
  constructor(verbose = false) { this.verbose = verbose; }
  finish() {
    console.log("comparisons", this.cases, "reports", this.reports, "linked commands", this.commands,
      "CSV pairs", this.exports, "failures", this.failed);
    for (const [key, cases] of this.mismatches) {
      console.log(key, cases.length, cases.slice(0, 4).join(","));
    }
  }
  compare(name, left, right) {
    ++this.cases;
    const diff = [];
    let mismatch = false;
    for (const key of new Set([...Object.keys(left), ...Object.keys(right)])) {
      const sample = first(left[key], right[key], key);
      if (sample) {
        mismatch = true;
        if (!this.mismatches.has(key)) this.mismatches.set(key, []);
        const cases = this.mismatches.get(key);
        if (!cases.length || this.verbose || key === "envelope" || key === "totals") diff.push(sample);
        cases.push(name);
      }
    }
    if (diff.length) console.log(name, diff.join(" | "));
    if (mismatch) ++this.failed;
  }
  check(name, ok) {
    if (!ok) {
      ++this.failed;
      console.log(name, "failed");
    }
  }
  report(name, a, b) {
    ++this.reports;
    const pair = [inspect(a), inspect(b)];
    if (["all", "month", "recent", "today", "blankRange"].includes(name)) {
      // Relative ranges can issue more (or fewer) links as the calendar
      // moves. Validate both sides separately from the fixed inputs.
      this.calendar[name] = pair.map(d => d.links.length);
      this.check(name + " link count", this.calendar[name][0] === this.calendar[name][1]);
    }
    for (const [i, d] of pair.entries()) {
      this.check(name + " " + i + " " + d.errors[0], !d.errors.length);
      this.commands += d.links.length;
    }
    if (this.verbose) {
      for (const key of Object.keys(pair[0].parts)) {
        const [l, r] = pair.map(d => d.parts[key]);
        if (!l?.attrs || !r?.attrs) continue;
        for (const attr of ["aria", "attrs"]) {
          const detail = first(l[attr], r[attr], key + "." + attr);
          if (detail) console.log(name, detail);
        }
      }
    }
    if (pair[0].age != null || pair[1].age != null)
      this.check(name + " probe age", pair.every(d => Number.isFinite(d.age))
        && Math.abs(pair[0].age - pair[1].age) < 3);
    for (const { report_scope: s } of pair) {
      this.check(name + " scope identity", s && typeof s.ledger_instance === "string" &&
        s.ledger_instance.length > 0 && s.timezone === "America/Toronto" &&
        typeof s.auto_transitions === "boolean" && Number.isSafeInteger(s.day_start) &&
        Number.isSafeInteger(s.day_end) && [23, 24, 25].includes((s.day_end - s.day_start) / 3600));
    }
    this.compare(name + " scope", { scope: a.report_scope }, { scope: b.report_scope });
    this.compare(name, pair[0].parts, pair[1].parts);
    return pair;
  }
  activity(name, a, b) {
    const digest = ({ csv, filename, row_count }) => ({ filename, row_count, sha256: sha(Buffer.from(csv, "utf8")) });
    const pair = [digest(a), digest(b)];
    ++this.exports;
    this.compare(name, { csv: pair[0] }, { csv: pair[1] });
  }
}
