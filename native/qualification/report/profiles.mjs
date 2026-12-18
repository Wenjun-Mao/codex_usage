import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import * as fs from "node:fs";
import { get } from "node:http";
import { join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { DatabaseSync } from "node:sqlite";
import { seed } from "./seed.mjs";

const repo = resolve(import.meta.dirname, "../../..");
export const sha = bytes => createHash("sha256").update(bytes).digest("hex");
const write = (path, data) => fs.writeFileSync(path, data, { flag: "wx", mode: 0o600 });

function environment(root, arm, timezone) {
  const dir = join(root, arm);
  const home = join(dir, "codex");
  const settings = join(dir, "settings");
  for (const sub of ["", "home", "codex", "codex/sessions", "settings", "tmp", "bin"]) {
    fs.mkdirSync(join(dir, sub), { mode: 0o700 });
  }
  write(join(settings, "settings.json"), JSON.stringify({
    schema_version: 1, codex_home: home, timezone, theme: "day", onboarding_complete: true,
    capture_interval_minutes: null, background_capture: false, daily_update_checks: false,
    auto_project_transitions: false,
  }));
  return {
    HOME: join(dir, "home"), CFFIXED_USER_HOME: join(dir, "home"), USERPROFILE: join(dir, "home"),
    CODEX_USAGE_NATIVE_SANDBOX: root, CODEX_HOME: home, CODEX_USAGE_DATA_DIR: settings,
    CODEX_CLI_PATH: join(dir, "bin", "missing"), PATH: join(dir, "bin"), TZ: "UTC",
    TMPDIR: join(dir, "tmp"), TEMP: join(dir, "tmp"), TMP: join(dir, "tmp"), LANG: "en_US.UTF-8",
  };
}

function client(child, port, token) {
  assert(Number.isInteger(port) && port > 0 && port < 65536 && token);
  return (route, params = {}) => new Promise((accept, reject) => {
    assert(child.exitCode === null && child.signalCode === null);
    const query = new URLSearchParams();
    for (const [key, values] of Object.entries(params)) {
      for (const v of [].concat(values)) query.append(key, v);
    }
    const req = get({
      host: "127.0.0.1", port, agent: false, path: "/v1/" + route + "?" + query,
      headers: { Authorization: "Bearer " + token, Connection: "close" },
    }, res => {
      const chunks = [];
      res.on("data", buf => chunks.push(buf));
      res.on("error", reject);
      res.on("end", () => {
        try {
          assert.equal(res.headers["cache-control"], "no-store");
          accept({ status: res.statusCode, body: JSON.parse(Buffer.concat(chunks)) });
        } catch { reject(new Error("invalid " + route + " HTTP response")); }
      });
    });
    req.on("error", reject);
    req.setTimeout(15000, () => req.destroy(new Error("HTTP timeout")));
  });
}

async function waitFor(child, name, attempt) {
  for (let i = 0; i < 400; ++i) {
    assert(child.exitCode === null && child.signalCode === null, name + " server exited");
    const result = await attempt();
    if (result) return result;
    await sleep(25);
  }
  throw Error(name + " server readiness timed out");
}

async function rust(child, folder) {
  const descriptor = join(folder, "agent.json");
  return waitFor(child, "Native", async () => {
    if (!fs.existsSync(descriptor)) return;
    const d = JSON.parse(fs.readFileSync(descriptor));
    assert.equal(d.pid, child.pid);
    assert.equal(d.parent_pid, process.pid);
    const query = client(child, d.port, d.token);
    const { body, status } = await query("status");
    assert.equal(status, 200);
    if (body.capture_running || body.last_capture_outcome === "never") return;
    assert.equal(body.last_capture_outcome, "success");
    return query;
  });
}

async function python(child) {
  let result = "";
  child.stdout.on("data", buf => { result += buf; });
  return waitFor(child, "Reference", () => {
    if (!result.includes("\n")) return;
    const [port, token] = result.trim().split(" ");
    return client(child, Number(port), token);
  });
}

async function retire(child) {
  if (!child.pid || child.exitCode !== null || child.signalCode !== null) return;
  const done = new Promise(resolve => child.once("exit", resolve));
  if (child.stdin) child.stdin.end();
  else child.kill("SIGTERM");
  const timer = setTimeout(() => child.kill("SIGKILL"), 3000);
  await done;
  clearTimeout(timer);
}

export async function profiles(scenario, timezone, run, packaged) {
  const root = fs.realpathSync(fs.mkdtempSync("/tmp/cu-report-"));
  const children = [];
  async function start(exe, args, env, stdio) {
    const child = spawn(exe, args, { cwd: root, env, stdio });
    children.push(child);
    await once(child, "spawn");
    return child;
  }
  try {
    assert.equal(fs.statSync(root).mode & 0o777, 0o700);
    const marker = join(root, ".codex-usage-sandbox");
    write(marker, "codex-usage-test-v1\n");
    assert.equal(fs.statSync(marker).mode & 0o777, 0o600);
    const env = environment(root, "candidate", timezone);
    const ref = environment(root, "reference", timezone);
    const agent = join(root, "codex-usage-agent");
    const pin = packaged?.pin ?? process.env.NATIVE_QUALIFY_RELEASE_SHA256;
    const source = packaged?.file ??
      join(repo, "native/target", pin === undefined ? "debug" : "release", "codex-usage-agent");
    assert.ok(fs.lstatSync(source).isFile());
    fs.copyFileSync(source, agent, fs.constants.COPYFILE_EXCL);
    if (pin !== undefined) assert.equal(sha(fs.readFileSync(agent)), pin, "wrong release collector");
    fs.chmodSync(agent, 0o700);
    console.log(scenario, timezone, "agent", sha(fs.readFileSync(agent)));
    const child = await start(agent, ["--parent-pid", String(process.pid), "--launch-id", "b".repeat(48)],
      env, ["ignore", "ignore", "inherit"]);
    const folder = join(env.CODEX_HOME, ".codex-usage");
    const native = await rust(child, folder);

    // No sessions or scheduled captures. Seed once, snapshot before either report.
    const db = new DatabaseSync(join(folder, "usage-ledger.sqlite3"));
    try {
      db.function("codex_usage_writer_epoch", { deterministic: true }, () => 1n);
      db.exec("BEGIN IMMEDIATE");
      seed(db, scenario);
      assert.deepEqual(db.prepare("PRAGMA foreign_key_check").all(), []);
      db.exec("COMMIT");
      const shadow = join(ref.CODEX_HOME, ".codex-usage");
      fs.mkdirSync(shadow, { mode: 0o700 });
      db.prepare("VACUUM INTO ?").run(join(shadow, "usage-ledger.sqlite3"));
      // VACUUM INTO resets journal mode; the oracle publishes while a reader is pinned.
      const copy = new DatabaseSync(join(shadow, "usage-ledger.sqlite3"));
      try { copy.exec("PRAGMA journal_mode=WAL"); } finally { copy.close(); }
    } finally { db.close(); }
    const oracle = await start(join(repo, ".venv/bin/python"), ["-B", "-I", join(import.meta.dirname, "oracle.py")],
      ref, ["pipe", "pipe", "inherit"]);
    const advance = () => {
      for (const arm of [ref, env]) {
        const path = join(arm.CODEX_HOME, ".codex-usage/usage-ledger.sqlite3");
        const writer = new DatabaseSync(path);
        try {
          writer.function("codex_usage_writer_epoch", { deterministic: true }, () => 1n);
          writer.exec(`
            BEGIN IMMEDIATE;
            UPDATE ledger_usage_events SET input_tokens=input_tokens+1, total_tokens=total_tokens+1
              WHERE context_id=3;
            UPDATE ledger_meta SET value='74' WHERE key='ledger_revision';
            COMMIT;
          `);
        } finally { writer.close(); }
      }
    };
    await run(await python(oracle), native, advance);
  } finally {
    await Promise.all(children.map(retire));
    fs.rmSync(root, { recursive: true, force: true });
  }
}
