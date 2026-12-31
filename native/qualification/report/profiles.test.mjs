import assert from "node:assert/strict";
import * as fs from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join } from "node:path";
import test from "node:test";
import { createReportRoot } from "./profiles.mjs";

test("report sandbox uses the OS spelling even with a Windows temp alias", t => {
  const parent = fs.mkdtempSync(join(tmpdir(), "cu-MixedCase-"));
  t.after(() => fs.rmSync(parent, { recursive: true, force: true, maxRetries: 5 }));
  // A case variant exercises the alias even on volumes with 8.3 names disabled.
  const spelling = process.platform === "win32"
    ? join(dirname(parent), basename(parent).replace("MixedCase", "mixedcase"))
    : parent;
  const root = createReportRoot(spelling);
  assert.equal(dirname(root), fs.realpathSync.native(parent));
  assert.equal(root, fs.realpathSync.native(root));
  assert.ok(fs.lstatSync(root).isDirectory());
  assert.deepEqual(fs.readdirSync(root), []);
});
