"use strict";

const assert = require("node:assert/strict");
const { readFileSync } = require("node:fs");
const test = require("node:test");
const { inspectExecutable } = require("./executable.cjs");
const { inspectRelease } = require("./release.cjs");

// Layout-only PE image, not runnable. No Windows toolchain needed for parser tests.
function windows(importName = "KERNEL32.dll") {
  const b = Buffer.alloc(1024);
  const header = 0x80;
  const opt = header + 24;
  const section = opt + 240;
  b.write("MZ");
  b.writeUInt32LE(header, 0x3c);
  b.write("PE", header);
  b.writeUInt16LE(0x8664, header + 4);
  b.writeUInt16LE(1, header + 6);
  b.writeUInt16LE(240, header + 20);
  b.writeUInt16LE(2, header + 22);
  b.writeUInt16LE(0x20b, opt);
  b.writeUInt32LE(0x1000, opt + 16);
  b.writeUInt16LE(3, opt + 68);
  b.writeUInt32LE(16, opt + 108);
  b.writeUInt32LE(0x1010, opt + 120);
  b.writeUInt32LE(40, opt + 124);
  b.writeUInt32LE(0x1000, section + 12);
  b.writeUInt32LE(512, section + 16);
  b.writeUInt32LE(512, section + 20);
  b.writeUInt32LE(0x20000000, section + 36);
  b.writeUInt32LE(0x1080, 0x210 + 12);
  b.write(importName, 0x280);
  return b;
}

const inspect = data => inspectExecutable(data, "win32-x64");

test("PE parser requires Windows x64 native executable and bounded ordinary imports", () => {
  assert.deepEqual(inspect(windows()).imports, ["kernel32.dll"]);
  assert.throws(() => inspect(windows("python312.dll")), /Python/);
  assert.throws(() => inspect(windows("sidecar.dll")), /Unexpected DLL/);
  assert.throws(() => inspect(windows("..\\kernel32.dll")), /Unexpected DLL/);
  assert.throws(() => inspectExecutable(windows(), "darwin-arm64"), /Mach-O/);
  assert.throws(() => inspect(windows().subarray(0, 1000)), /Truncated/);
  for (const [offset, value] of [
    [0x84, 0xaa64], [0x96, 0x2002], [0x98, 0x10b], [0x98 + 68, 2],
    [0x98 + 112 + 13 * 8, 1], [0x210 + 12, 0x3000], [0x98 + 124, 20],
  ]) {
    const binary = windows();
    binary.writeUInt16LE(value, offset);
    assert.throws(() => inspect(binary));
  }
});

test("refuse scripts, ZIP payloads, unsupported targets and truncated native headers", () => {
  for (const target of ["darwin-arm64", "win32-x64"]) {
    for (const header of ["#!/bin/sh", "PK\x03\x04", "MZ", "\xcf\xfa\xed\xfe"]) {
      assert.throws(() => inspectExecutable(Buffer.from(header.padEnd(512), "latin1"), target));
    }
  }
  assert.throws(() => inspectExecutable(windows(), "linux-x64"), /Unsupported/);
});

test("production disallows dynamic MSVC and embedded build paths", () => {
  assert.equal(inspectRelease(windows(), "win32-x64").collector_sha256.length, 64);
  assert.throws(() => inspectRelease(windows("VCRUNTIME140.dll"), "win32-x64"), /language runtime/);
  for (const [value, encoding, offset] of [
    ["/Users/builder/work", "latin1", 0x310],
    ["C:\\Users\\builder\\.cargo\\registry\\src", "utf16le", 0x311],
    ["/home/runner/work", "utf16le", 0x310],
  ]) {
    const binary = windows();
    binary.write(value, offset, encoding);
    assert.throws(() => inspectRelease(binary, "win32-x64"), /builder path/);
  }
});

test("archive signatures are binary; pointer bytes are not folded to uppercase", () => {
  const image = windows();
  // Observed little-endian native addresses in the release Mach-O.
  for (const [index, offset] of [0x7a7970, 0x7a7950].entries()) {
    image.writeUInt32LE(offset, 0x310 + index * 4);
  }
  assert.deepEqual(inspect(image).imports, ["kernel32.dll"]);
  for (const [value, offset, enc] of [
    ["PYZ\0", 0x310, "latin1"], ["PYZ\0", 0x311, "utf16le"],
    ["PYZ\0", 0x310, "utf16le"], ["LiBPytHon", 0x311, "latin1"],
  ]) {
    const withMarker = Buffer.from(image);
    withMarker.write(value, offset, enc);
    assert.throws(() => inspect(withMarker), /Python/);
  }
});

test("marker rejection reports the byte location without trusting the candidate header", () => {
  for (const [marker, at, encoding, expected] of [
    ["PYZ\0", 0x310, "latin1", /PYZ latin1 at 0x310 \(\.text\+0x110\)/],
    ["PYZ\0", 0x311, "utf16le", /PYZ utf16le at 0x311 \(\.text\+0x111\)/],
    ["python312.dll", 0x312, "utf16le", /name utf16le at 0x312/],
    ["_MEIPASS", 0x311, "latin1", /name latin1 at 0x311/],
    ["4d45490c0b0a0b0e", 0x310, "hex", /MEI at 0x310/],
  ]) {
    const b = windows();
    b.write(".text", 0x98 + 240);
    b.write(marker, at, encoding);
    assert.throws(() => inspect(b), expected);
    b.writeUInt32LE(0xffffffff, 0x3c);
    assert.throws(() => inspect(b), /Python runtime or packer marker/);
  }
});

test("matching Windows instruction bytes alone never authorize a PYZ marker", () => {
  const b = Buffer.alloc(0x1000);
  windows().copy(b);
  const section = 0x98 + 240;
  b.write(".text", section);
  b.writeUInt32LE(0xe00, section + 8);
  b.writeUInt32LE(0xe00, section + 16);
  b.writeUInt32LE(0x60000020, section + 36);
  assert.deepEqual(inspect(b).imports, ["kernel32.dll"]);
  b.write("8bcd412bcf85c97e51488b0550595a00488b1d21525a004c63f1492b", 0x600, "hex");
  assert.throws(() => inspect(b), /Python runtime or packer marker: PYZ latin1 at 0x60c/);
  const duplicate = Buffer.from(b);
  duplicate.write("PYZ\0", 0xb00);
  assert.throws(() => inspect(duplicate), /Python runtime or packer marker/);
  b.write("libpython", 0xc01, "utf16le");
  assert.throws(() => inspect(b), /name utf16le at 0xc01/);
});

test("the Windows pair is neither a general duplicate nor a section-name exception", () => {
  const image = Buffer.alloc(0x2000);
  windows().copy(image);
  const first = 0x98 + 240;
  image.writeUInt16LE(3, 0x86);
  for (const [i, name] of [".text", ".rdata", ".pdata"].entries()) {
    const s = first + 40 * i;
    image.write(name, s);
    image.writeUInt32LE(512, s + 8);
    image.writeUInt32LE(0x1000 * (i + 1), s + 12);
    image.writeUInt32LE(i === 2 ? 0x1a00 : 512, s + 16);
    image.writeUInt32LE((i + 1) * 512, s + 20);
    image.writeUInt32LE(i ? 0x40000040 : 0x60000020, s + 36);
  }
  assert.deepEqual(inspect(image).imports, ["kernel32.dll"]);
  image.writeUInt32LE(0x005a5950, 0x450);
  image.writeUInt32LE(0x005a5950, 0x600);
  assert.throws(() => inspect(image), /PYZ latin1 at 0x450/);
  image.writeUInt32LE(0x005a5950, 0x800);
  assert.throws(() => inspect(image), /PYZ latin1 at 0x800/);
});

// Supply the extracted collector explicitly for a release replay. No binary
// fixture in the repository, no network, and never execute the supplied file.
if (process.argv[2] === "--exception-pair") {
  test("Windows 3.1.4 pair is bound to the exact function and metadata", () => {
    const image = readFileSync(process.argv[3]);
    const map = image.indexOf("PYZ\0");
    const entry = image.indexOf("PYZ\0", map + 1);
    assert.equal(map, 0xf3dddc);
    assert.equal(entry, 0x101c68c);
    const fn = 0x5a5950 - 0x1000 + 0x400;
    const before = Buffer.from(image);
    assert.equal(inspectRelease(image, "win32-x64").format, "PE32+ x64 Windows");
    assert.deepEqual(image, before);
    const h = image.readUInt32LE(0x3c);
    for (const at of [fn, fn + 138, fn + 328, map - 84, map - 64, map - 40,
      map - 4, map, map + 23, entry, entry + 4, entry + 8, entry + 12, entry + 20,
      h + 24 + 136, h + 24 + 140]) {
      const copy = Buffer.from(image);
      copy[at] ^= 1;
      assert.throws(() => inspect(copy), /Python runtime or packer marker/);
    }
    for (const [value, encoding] of [["PYZ\0", "latin1"], ["PYZ\0", "utf16le"],
      ["libpython", "latin1"], ["4d45490c0b0a0b0e", "hex"]]) {
      const copy = Buffer.from(image);
      copy.write(value, fn - 600, encoding);
      assert.throws(() => inspect(copy), /Python runtime or packer marker/);
    }
  });
} else if (process.argv[2]) {
  test("real Windows 3.1.3 load remains bound to the exact approved function", () => {
    const image = readFileSync(process.argv[2]);
    const marker = image.indexOf("PYZ\0");
    assert(marker >= 600 && image.indexOf("PYZ\0", marker + 1) === -1);
    const before = Buffer.from(image);
    assert.equal(inspectRelease(image, "win32-x64").format, "PE32+ x64 Windows");
    assert.deepEqual(image, before);
    for (const delta of [-500, -1, 4, 1027]) {
      const copy = Buffer.from(image);
      copy[marker + delta] ^= 1;
      assert.throws(() => inspect(copy), /Python runtime or packer marker/);
    }
    for (const [value, encoding] of [["PYZ\0", "latin1"], ["PYZ\0", "utf16le"],
      ["python313.dll", "utf16le"], ["4d45490c0b0a0b0e", "hex"]]) {
      const copy = Buffer.from(image);
      copy.write(value, marker - 600, encoding);
      assert.throws(() => inspect(copy), /Python runtime or packer marker/);
    }
  });
}
