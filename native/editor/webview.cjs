"use strict";

// Script-disabled VS Code OOPIF: no Runtime.evaluate, injected JavaScript or
// command substitution. Only connect to the supervisor-verified browser socket.
const assert = require("node:assert/strict");
const { setTimeout: pause } = require("node:timers/promises");
const ID = "local-only.codex-usage-rust-local-only";

async function wait(check, label, ms = 30000) {
  const deadline = performance.now() + ms;
  do {
    const result = await check();
    if (result) return result;
    await pause(50);
  } while (performance.now() < deadline);
  throw new Error(label);
}

function connect({ port, endpoint }) {
  assert(Number.isInteger(port) && port > 1023 && port <= 65535);
  assert.match(endpoint, /^\/devtools\/browser\/[a-f0-9-]{36}$/);
  const socket = new WebSocket("ws://127.0.0.1:" + port + endpoint);
  const pending = new Map();
  let id = 0;
  socket.addEventListener("message", ({ data }) => {
    const reply = JSON.parse(data);
    pending.get(reply.id)?.(reply);
  });
  socket.addEventListener("close", () => {
    for (const reject of pending.values()) reject({ error: { message: "CDP closed" } });
  });
  return {
    close: () => socket.close(),
    async send(method, params = {}, sessionId) {
      await wait(() => socket.readyState === 1, "CDP open", 5000);
      const key = ++id;
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => finish({ error: { message: "CDP timeout" } }), 5000);
        function finish(reply) {
          pending.delete(key);
          clearTimeout(timer);
          if (reply.error) reject(new Error(reply.error.message));
          else resolve(reply.result);
        }
        pending.set(key, finish);
        socket.send(JSON.stringify({ id: key, sessionId, method, params }));
      });
    },
  };
}

function* nodes(item) {
  yield item;
  for (const child of item.children ?? []) yield* nodes(child);
  for (const child of item.shadowRoots ?? []) yield* nodes(child);
  if (item.contentDocument) yield* nodes(item.contentDocument);
}

function attr(item, name) {
  const list = item?.attributes ?? [];
  for (let i = 0; i < list.length; i += 2) if (list[i] === name) return list[i+1];
}

const text = item => Array.from(nodes(item), n => n.nodeType === 3 ? n.nodeValue : "").join("").trim();
const has = (item, name) => (attr(item, "class") ?? "").split(/\s+/).includes(name);
const elements = item => (item.children ?? []).filter(n => n.nodeType === 1);
const href = n => attr(n, "href") ?? "";
const command = name => "command:codexUsage." + name;

function action(n) {
  const args = JSON.parse(decodeURIComponent(href(n).split("?")[1]));
  assert(Array.isArray(args) && args.length === 1);
  return args[0];
}

function view(root) {
  const frame = Array.from(nodes(root)).find(n => attr(n, "id") === "active-frame");
  if (frame && !frame.contentDocument) return;
  const all = Array.from(nodes(frame?.contentDocument ?? root));
  const find = name => all.find(n => has(n, name));
  const bar = find("companion-actions");
  assert(!all.some(n => has(n, "notice") && has(n, "error")), "dashboard error");
  if (!bar || find("loading") || find("cu-retained") || all.some(n => attr(n, "role") === "status"
      && has(n, "notice"))) return;
  const link = name => all.find(n => href(n) === command(name));
  const issued = name => all.filter(n => href(n).startsWith(command(name) + "?"));
  const chart = find("usage-breakdown");
  const kpis = Object.fromEntries(all.filter(n => has(n, "kpi")).map(n => {
    const [label, value, detail] = elements(n).map(text);
    return [label, { value, detail }];
  }));
  const meters = all.filter(n => n.nodeName === "METER").map(n => Number(attr(n, "value")));
  const filter = link("selectProjects");
  const count = attr(bar, "data-project-count");
  // Older packages have a permanent project picker. The compact header
  // only shows the picker for a fixed selection. Reject inconsistent views.
  let project;
  if (count === undefined && filter) project = text(filter);
  else if (count === "0" && !filter) project = "All Projects";
  else if (/^[1-9]\d*$/.test(count) && filter && text(filter) === "Filtered"
      && attr(filter, "aria-label")?.startsWith(count + " ")) {
    project = count + (count === "1" ? " Project" : " Projects");
  }
  const capture = link("captureNow");
  if (!project || !capture || text(capture) !== "Capture Usage") return;
  return {
    bar, issued, find, link, chart, kpis, meters, project, capture,
    state: chart && JSON.parse(attr(chart, "data-state")),
    rows: all.filter(n => n.nodeName === "TR" && elements(n)[0]?.nodeName === "TD"),
  };
}

function usageChecks(doc, step, subset = false) {
  const count = 2 + step - Number(subset);
  const kpi = doc.kpis["Total Tokens"];
  const price = doc.kpis["API-Equivalent Cost"];
  const balance = doc.find("allowance-credit-balance");
  const reading = doc.find("allowance-observation");
  return {
    project: doc.project === (subset ? "1 Project" : "All Projects"),
    tokens: kpi?.value === count * 110 + ",000",
    events: kpi?.detail === count + " usage events",
    price: price?.value === "$" + (count / 2).toFixed(2),
    meters: doc.meters.length === 2 && doc.meters.includes(84 - step * 10)
      && doc.meters.includes(88 - step * 10),
    balance: !!balance && text(balance).includes(900 - step + ".25"),
    chart: !!doc.chart,
    reading: !!reading && text(reading).includes("Current reading"),
  };
}

function usage(doc, step, subset = false) {
  return Object.values(usageChecks(doc, step, subset)).every(Boolean);
}

class Webview {
  constructor(endpoint, diagnostics = {}) {
    this.diagnostics = diagnostics;
    this.cdp = connect(endpoint);
  }

  async document() {
    if (!this.session) {
      const { targetInfos } = await this.cdp.send("Target.getTargets");
      this.diagnostics.connected = true;
      const frames = targetInfos.filter(t => t.type === "iframe" && t.url.startsWith("vscode-webview://"));
      this.diagnostics.frames = frames.length;
      this.diagnostics.identified = frames.filter(t => new URL(t.url).searchParams.has("extensionId")).length;
      const matches = targetInfos.filter(t => t.type === "iframe"
        && t.url.startsWith("vscode-webview://") && new URL(t.url).searchParams.get("extensionId") === ID);
      if (!matches.length) return;
      assert.equal(matches.length, 1);
      const result = await this.cdp.send("Target.attachToTarget", {
        targetId: matches[0].targetId, flatten: true,
      });
      this.session = result.sessionId;
      this.diagnostics.attached = true;
    }
    return view((await this.send("DOM.getDocument", { depth: -1, pierce: true })).root);
  }

  send(method, params) {
    return this.cdp.send(method, params, this.session);
  }

  async rendered(predicate) {
    return wait(async () => {
      try {
        const doc = await this.document();
        this.diagnostics.document = !!doc;
        if (!doc || !predicate(doc)) return;
        for (const item of [doc.capture, doc.chart ?? doc.rows[0]]) {
          const { model } = await this.send("DOM.getBoxModel", { nodeId: item.nodeId });
          if (!model.width || !model.height) return;
        }
        return doc;
      } catch (error) {
        // Replacement frames can invalidate DOM node IDs. Never retry mouse input.
        if (/Session with given id not found|Target closed/i.test(error.message)) this.session = null;
        else if (!/No node|Could not find node|Could not compute box model/.test(error.message)) throw error;
      }
    }, "dashboard render");
  }

  async quad(node) {
    const { quads } = await this.send("DOM.getContentQuads", { nodeId: node.nodeId });
    assert(quads.length, "hidden action");
    return quads[0];
  }

  async click(doc, node) {
    assert(node && href(node).startsWith(command("")));
    await this.send("DOM.scrollIntoViewIfNeeded", { nodeId: node.nodeId });
    const center = async () => {
      const q = await this.quad(node);
      return { x: (q[0]+q[2]+q[4]+q[6])/4, y: (q[1]+q[3]+q[5]+q[7])/4 };
    };
    let point = await center();
    const bottom = Math.max(...(await this.quad(doc.bar)).filter((_, i) => i % 2));
    if (point.y <= bottom + 12 && !Array.from(nodes(doc.bar)).includes(node)) {
      await this.send("Input.dispatchMouseEvent", {
        type: "mouseWheel", x: point.x, y: bottom + 20, deltaX: 0, deltaY: point.y - bottom - 20,
      });
      await pause(150);
      point = await center();
    }
    await this.send("Input.dispatchMouseEvent", { type: "mouseMoved", ...point });
    const hit = await this.send("DOM.getNodeForLocation", {
      x: Math.round(point.x), y: Math.round(point.y),
    });
    assert(Array.from(nodes(node)).some(n => n.backendNodeId === hit.backendNodeId), "occluded action");
    for (const type of ["mousePressed", "mouseReleased"]) {
      await this.send("Input.dispatchMouseEvent", { type, ...point, button: "left", clickCount: 1 });
    }
  }
}

module.exports = { ID, Webview, action, attr, text, usage, usageChecks, view, wait };
