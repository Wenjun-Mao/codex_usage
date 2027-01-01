// Local, offline sensitivity checks. Never touch the checkout or its build cache.
import { cpSync, lstatSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { cases } from "./cases.mjs";

const source = fileURLToPath(new URL("../../", import.meta.url));
const work = mkdtempSync(join(tmpdir(), "usage-mutations-"));

// A build error, unrelated panic, or broken fixture is not evidence that
// the assertion detected this substitution. Match only the test's output.
function intendedFailure(log, suite, test, expected) {
  const marker = `---- ${test} stdout ----`;
  const body = log.split(marker)[1]?.split("\nfailures:")[0].trim();
  if (!body || !expected || expected === "masked") return false;
  if (expected.startsWith("Error: ")) return body === expected;
  const [site, ...message] = body.replaceAll("\\", "/").split("\n");
  const path = site.split("panicked at ")[1];
  return (path?.includes(`tests/${suite}.rs:`) || path?.includes(`tests/${suite}/`)) &&
    message.join("\n").includes(expected);
}

function execute([pkg, suite, test], expected) {
  const run = spawnSync("cargo", [
    "test", "--frozen", "--color", "never", "-p", pkg, "--test", suite, "--", "--exact", test,
  ], {
    cwd: work, encoding: "utf8", timeout: 300_000, maxBuffer: 4 << 20,
    env: { ...process.env, CARGO_TARGET_DIR: join(work, "target"), CARGO_NET_OFFLINE: "true" },
  });
  if (run.error) throw run.error;
  const log = (run.stdout + "\n" + run.stderr).replaceAll("\r\n", "\n");
  if (run.status === 0 && log.includes(`test ${test} ... ok\n`)
      && log.includes("test result: ok. 1 passed; 0 failed;")) return false;
  if (expected && run.status === 101 && log.includes(`test ${test} ... FAILED\n`)
      && log.includes("test result: FAILED. 0 passed; 1 failed;")
      && intendedFailure(log, suite, test, expected)) return true;
  throw Error(`Invalid run of ${pkg}/${suite}/${test}:\n${log.slice(-1600)}`);
}

function run() {
  for (const item of ["Cargo.toml", "Cargo.lock", "src", "crates", "tests", "examples"]) {
    cpSync(join(source, item), join(work, item), { recursive: true, filter(path) {
      if (lstatSync(path).isSymbolicLink()) throw Error("Unexpected link in fixture source");
      return true;
    } });
  }
  const witnesses = new Map();
  for (const [name, file, before, after, witness, expected] of cases) {
    const content = readFileSync(join(work, "crates", file), "utf8");
    if (!expected || before === after || content.split(before).length !== 2) {
      throw Error(`Expected exactly one mutation site for: ${name}`);
    }
    witnesses.set(witness.join("/"), witness);
  }
  for (const test of witnesses.values()) execute(test);
  console.log(`${witnesses.size} clean witnesses passed`);
  const survivors = [];
  let controls = 0;
  for (const [name, file, before, after, witness, expected] of cases) {
    const path = join(work, "crates", file);
    const content = readFileSync(path, "utf8");
    let detected;
    try {
      writeFileSync(path, content.replace(before, () => after));
      detected = execute(witness, expected);
    } finally {
      writeFileSync(path, content);
    }
    if (expected === "masked") {
      if (detected) throw Error(`Independent check lost: ${name}`);
      console.log(`masked by independent guard: ${name}`);
      controls++;
      continue;
    }
    if (!detected) survivors.push(name);
    console.log(`${detected ? "detected" : "SURVIVED"}: ${name}`);
  }
  if (survivors.length) throw Error(`Undetected: ${survivors.join(", ")}`);
  for (const test of witnesses.values()) execute(test);
  const count = cases.length - controls;
  console.log(`Detected ${count}/${count}; ${controls} masked controls; restored witnesses passed`);
}

try {
  run();
} finally {
  rmSync(work, { recursive: true, force: true, maxRetries: 3 });
}
