"use strict";

const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const fs = require("node:fs");
const { inspectExecutable } = require("./executable.cjs");

function inspectRelease(bytes, target) {
  const info = inspectExecutable(bytes, target);
  assert(!info.imports.some(name => /sqlite|python|vcruntime|msvcp\d/i.test(name)),
    "The native collector must bundle SQLite and not require a language runtime");
  const privatePath = /(?:[a-z]:[\\/](?:users|a[\\/]_work)[\\/]|[\\/]\.cargo[\\/]registry[\\/]|\/(?:Users|home)\/[^/\s\0]+\/)/i;
  for (const [encoding, start] of [["latin1", 0], ["utf16le", 0], ["utf16le", 1]]) {
    assert(!privatePath.test(bytes.toString(encoding, start)), "Absolute builder path in collector");
  }
  return { ...info, collector_sha256: createHash("sha256").update(bytes).digest("hex") };
}

if (require.main === module) {
  const [, , target, file] = process.argv;
  process.stdout.write(JSON.stringify(inspectRelease(fs.readFileSync(file), target)));
}

module.exports = { inspectRelease };
