"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const { select, total, Desktop } = require("./controls.cjs");
const { view } = require("../../../editor/webview.cjs");

const id = "synthetic.codex-usage-dashboard";
const frame = { type: "iframe", targetId: "frame", url: "vscode-webview://trial/index.html?extensionId=" + id };
const page = { type: "page", targetId: "workbench", url: "vscode-file://vscode-app/out/workbench.html" };

test("compact header verifies the project scope even without an all-projects link", () => {
  const link = (cmd, label) => ({
    attributes: ["href", "command:codexUsage." + cmd, "aria-label", "1 project selected"],
    children: [{ nodeType: 3, nodeValue: label }],
  });
  const root = (count, label) => ({
    attributes: ["class", "companion-actions", ...(count == null ? [] : ["data-project-count", count])],
    children: [link("captureNow", "Capture Usage"), ...(label ? [link("selectProjects", label)] : [])],
  });
  assert.equal(view(root(null, "All Projects")).project, "All Projects");
  assert.equal(view(root("0")).project, "All Projects");
  assert.equal(view(root("1", "Filtered")).project, "1 Project");
  const retained = root("0");
  retained.children.push({ attributes: ["class", "cu-retained"] });
  assert.equal(view(retained), undefined);
  for (const inconsistent of [root(null), root("1"), root("0", "Filtered"), root("2", "Filtered")]) {
    assert.equal(view(inconsistent), undefined);
  }
});

test("attach only to one VS Code workbench and the specific extension's iframe", () => {
  const foreign = [
    { ...frame, url: frame.url + "-other" },
    { ...page, url: "https://synthetic.invalid/workbench.html" },
    { ...frame, url: "https://synthetic.invalid/?extensionId=" + id },
    { ...frame, type: "page" },
  ];
  assert.equal(select(foreign), undefined);
  assert.equal(select(foreign, id), undefined);
  assert.equal(select([...foreign, page, frame]), page.targetId);
  assert.equal(select([...foreign, page, frame], id), frame.targetId);
  assert.throws(() => select([page, page]), /ambiguous/);
  assert.throws(() => select([frame, frame], id), /ambiguous/);
});

test("use the exact active-frame token KPI, not other numbers or an old frame", () => {
  const node = (name, label) => ({
    nodeType: 1, attributes: ["class", name], children: [{ nodeType: 3, nodeValue: label }],
  });
  const card = value => ({ attributes: ["class", "kpi"], children: [
    node("kpi-label", "Total Tokens"), node("kpi-value", value), node("kpi-detail", "257 usage events"),
  ] });
  const active = { attributes: ["id", "active-frame"], contentDocument: { children: [card("291,000")] } };
  const root = { children: [card("326,000"), active] };
  assert.equal(total(root).value, "291,000");
  assert.equal(total(root).detail, "257 usage events");
  active.contentDocument.children.push(card("326,000"));
  assert.throws(() => total(root));
});

test("a hidden or covered element is not actionable", async () => {
  const ui = Object.create(Desktop.prototype);
  const sent = [];
  ui.send = async name => {
    sent.push(name);
    return { model: { width: 100, height: 40 }, backendNodeId: 99 };
  };
  ui.quad = async () => [0, 0, 100, 0, 100, 40, 0, 40];
  await assert.rejects(ui.visible({ nodeId: 1, backendNodeId: 2 }), /occluded/);
  assert(!sent.some(n => n.startsWith("Input.")));
  ui.send = async () => ({ model: { width: 0, height: 40 } });
  await assert.rejects(ui.visible({ nodeId: 1 }), /empty/);
});
