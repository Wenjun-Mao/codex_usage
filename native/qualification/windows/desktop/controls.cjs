"use strict";

// Reuse the script-disabled report reader and hit-tested command link clicks.
const assert = require("node:assert/strict");
const { Webview, attr, text, view, wait } = require("../../../editor/webview.cjs");

function* nodes(node) {
  yield node;
  for (const child of node.children || []) yield* nodes(child);
  for (const child of node.shadowRoots || []) yield* nodes(child);
  if (node.contentDocument) yield* nodes(node.contentDocument);
}

function select(targets, extensionId) {
  const matches = targets.filter(t => {
    if (extensionId) {
      return t.type === "iframe" && t.url.startsWith("vscode-webview://")
        && new URL(t.url).searchParams.get("extensionId")?.toLowerCase() === extensionId;
    }
    return t.type === "page" && /^vscode-file:\/\/vscode-app\/.*\/workbench\.html(?:[?#]|$)/.test(t.url);
  });
  assert(matches.length <= 1, "ambiguous target");
  return matches[0]?.targetId;
}

function total(root) {
  const frame = Array.from(nodes(root)).find(n => attr(n, "id") === "active-frame");
  const values = Array.from(nodes(frame?.contentDocument ?? root)).filter(n =>
    attr(n, "class")?.split(/\s+/).includes("kpi")
    && n.children?.some(c => c.nodeType === 1 && text(c) === "Total Tokens"));
  if (!values.length) return;
  assert.equal(values.length, 1);
  const [label, value, detail] = values[0].children.filter(n => n.nodeType === 1);
  assert.equal(text(label), "Total Tokens");
  assert(attr(value, "class").split(/\s+/).includes("kpi-value"));
  return { node: value, value: text(value), detail: text(detail) };
}

class Desktop extends Webview {
  constructor(endpoint, extensionId) {
    super(endpoint);
    this.extensionId = extensionId;
  }

  async attach(extensionId) {
    const { targetInfos } = await this.cdp.send("Target.getTargets");
    const targetId = select(targetInfos, extensionId);
    if (!targetId) return false;
    const result = await this.cdp.send("Target.attachToTarget", { targetId, flatten: true });
    this.session = result.sessionId;
    return true;
  }

  async visible(node) {
    const { nodeId } = node;
    await this.send("DOM.scrollIntoViewIfNeeded", { nodeId });
    const { model } = await this.send("DOM.getBoxModel", { nodeId });
    assert(model.width > 0 && model.height > 0, "empty control");
    const q = await this.quad(node);
    const x = Math.round((q[0] + q[4]) / 2);
    const y = Math.round((q[1] + q[5]) / 2);
    const hit = await this.send("DOM.getNodeForLocation", { x, y });
    assert(Array.from(nodes(node)).some(n => n.backendNodeId === hit.backendNodeId), "occluded control");
    return { x, y };
  }

  async open() {
    await wait(() => this.attach(), "workbench");
    const button = await wait(async () => {
      const { root } = await this.send("DOM.getDocument", { depth: 0 });
      const { nodeIds } = await this.send("DOM.querySelectorAll", {
        nodeId: root.nodeId, selector: "a.statusbar-item-label",
      });
      const buttons = [];
      for (const nodeId of nodeIds) {
        const { node } = await this.send("DOM.describeNode", { nodeId, depth: -1 });
        if (/^Codex Usage: Captured (?:Now|\d+m Ago)$/.test(text(node))) {
          buttons.push({ ...node, nodeId });
        }
      }
      assert(buttons.length <= 1, "ambiguous status");
      return buttons[0];
    }, "status", 65000);
    const point = await this.visible(button);
    for (const type of ["mousePressed", "mouseReleased"]) {
      await this.send("Input.dispatchMouseEvent", { type, ...point, button: "left", clickCount: 1 });
    }
    await this.cdp.send("Target.detachFromTarget", { sessionId: this.session });
    this.session = undefined;
  }

  async document() {
    if (!this.session && !(await this.attach(this.extensionId))) return;
    const { root } = await this.send("DOM.getDocument", { depth: -1, pierce: true });
    const doc = view(root);
    if (doc) return { ...doc, total: total(root) };
  }

  async read(tokens, events) {
    const doc = await this.rendered(d => d.chart && d.project === "All Projects"
      && d.total?.value === tokens.toLocaleString("en-US")
      && d.total.detail === events + " usage events");
    await this.visible(doc.total.node);
    return {
      doc,
      tokens: Number(doc.total.value.replaceAll(",", "")),
      events: Number.parseInt(doc.total.detail, 10),
    };
  }
}

module.exports = { Desktop, select, total };
