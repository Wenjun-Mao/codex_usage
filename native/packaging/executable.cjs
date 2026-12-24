"use strict";

const assert = require("node:assert/strict");

// Only accept thin, directly launchable executables. Never invoke the candidate,
// the OS loader or a dependency named by the image during inspection.
function cString(data, start, end) {
  const nul = data.indexOf(0, start);
  assert(start >= 0 && nul > start && nul < end, "Invalid import string");
  const name = data.toString("latin1", start, nul);
  assert(/^[ -~]+$/.test(name), "Invalid import encoding");
  return name;
}

function macho(data) {
  assert(data.readUInt32LE(0) === 0xfeedfacf && data.readUInt32LE(4) === 0x0100000c
    && data.readUInt32LE(12) === 2, "Expected arm64 Mach-O executable");
  const count = data.readUInt32LE(16);
  const end = 32 + data.readUInt32LE(20);
  assert(end <= data.length && count <= 4096, "Invalid Mach-O header");
  const dylibs = new Set([0xc, 0x80000018, 0x8000001f, 0x20, 0x80000023]);
  const imports = [];
  let mac = false;
  let entry;
  let textEnd = 0;
  let imageEnd = 0;
  let loader = false;
  let pos = 32;
  for (let i = 0; i < count; i++) {
    const cmd = data.readUInt32LE(pos);
    const size = data.readUInt32LE(pos + 4);
    assert(size >= 8 && size % 8 === 0 && pos + size <= end, "Invalid load command");
    if (dylibs.has(cmd) || cmd === 0xe) {
      const offset = data.readUInt32LE(pos + 8);
      const minimum = cmd === 0xe ? 12 : 24;
      assert(offset >= minimum && offset < size, "Invalid dylib offset");
      const name = cString(data, pos + offset, pos + size);
      if (cmd === 0xe) {
        assert(!loader && name === "/usr/lib/dyld", "Unexpected Mach-O loader");
        loader = true;
      } else {
        assert(/^\/(usr\/lib\/|System\/Library\/Frameworks\/)/.test(name)
          && !name.includes(".."), "Non-system dylib: " + name);
        imports.push(name);
      }
    } else if (cmd === 0x19) { // LC_SEGMENT_64
      assert(size >= 72);
      const start = Number(data.readBigUInt64LE(pos + 40));
      const limit = start + Number(data.readBigUInt64LE(pos + 48));
      assert(limit <= data.length, "Truncated Mach-O segment");
      imageEnd = Math.max(imageEnd, limit);
      if (start === 0 && (data.readUInt32LE(pos + 60) & 4)) textEnd = limit;
    } else if (cmd === 0x80000028) { // LC_MAIN
      assert(size === 24 && entry === undefined);
      entry = Number(data.readBigUInt64LE(pos + 8));
    } else if (cmd === 0x32 || cmd === 0x24) {
      assert(!mac && (cmd === 0x24 || data.readUInt32LE(pos + 8) === 1),
        "Expected macOS deployment target");
      mac = true;
    } else {
      assert(![0x8000001c, 0x27, 0x25, 0x2f, 0x30].includes(cmd),
        "Unsupported loader path/environment or platform");
    }
    pos += size;
  }
  assert(pos === end && mac && loader && entry >= end && entry < textEnd
    && imageEnd === data.length && imports.includes("/usr/lib/libSystem.B.dylib"),
  "Incomplete Mach-O or unexpected overlay");
  return { format: "Mach-O arm64 macOS", imports };
}

// OS imports plus the MSVC runtime used by dynamic-CRT builds. Never bundle DLLs.
const allowedDlls = new Set((
  "advapi32 bcrypt bcryptprimitives cabinet cfgmgr32 combase comctl32 comdlg32 " +
  "crypt32 cryptbase dbghelp dnsapi dwmapi gdi32 hid iphlpapi kernel32 kernelbase " +
  "msvcrt ncrypt netapi32 normaliz ntdll ole32 oleaut32 powrprof propsys psapi " +
  "rpcrt4 secur32 setupapi shell32 shlwapi sspicli synchronization ucrtbase " +
  "user32 userenv version wevtapi winhttp wininet winmm wintrust wldap32 ws2_32 " +
  "vcruntime140 vcruntime140_1 wtsapi32"
).split(" ").map(name => name + ".dll"));

function pe(data) {
  const header = data.readUInt32LE(0x3c);
  assert(data.readUInt16LE(0) === 0x5a4d && header >= 64 && header + 24 <= data.length
    && data.readUInt32LE(header) === 0x4550 && data.readUInt16LE(header + 4) === 0x8664
    && (data.readUInt16LE(header + 22) & 0x2002) === 2, "Expected x64 PE executable");
  const opt = header + 24;
  const count = data.readUInt16LE(header + 6);
  const table = opt + data.readUInt16LE(header + 20);
  assert(count && count <= 96 && table + count * 40 <= data.length
    && data.readUInt16LE(opt) === 0x20b && data.readUInt16LE(opt + 68) === 3
    && table >= opt + 240 && data.readUInt32LE(opt + 108) === 16, "Expected PE32+ console");
  const sections = [];
  let imageEnd = 0;
  for (let i = 0; i < count; i++) {
    const p = table + 40 * i;
    const base = data.readUInt32LE(p + 12);
    const size = data.readUInt32LE(p + 16);
    const start = data.readUInt32LE(p + 20);
    assert(start + size <= data.length, "Truncated PE section");
    imageEnd = Math.max(imageEnd, start + size);
    sections.push({ base, size, start, executable: !!(data.readUInt32LE(p + 36) & 0x20000000) });
  }
  function locate(rva, size) {
    const matches = sections.filter(s => s.base <= rva && rva + size <= s.base + s.size);
    assert(rva && matches.length === 1, "Invalid PE address");
    const s = matches[0];
    return { offset: s.start + rva - s.base, end: s.start + s.size, executable: s.executable };
  }
  assert(locate(data.readUInt32LE(opt + 16), 1).executable, "Invalid PE entry point");
  // Local unsigned builds only. No certificates/overlays, bound, delay or CLR imports.
  assert(imageEnd === data.length && [4, 11, 13, 14].every(i =>
    data.readBigUInt64LE(opt + 112 + i * 8) === 0n), "Unexpected PE overlay or directory");
  const length = data.readUInt32LE(opt + 124);
  const { offset } = locate(data.readUInt32LE(opt + 120), length);
  const imports = [];
  assert(length <= 65536, "Oversized PE import directory");
  for (let p = offset; p + 20 <= offset + length; p += 20) {
    if (data.subarray(p, p + 20).every(v => !v)) {
      assert(imports.length, "Missing PE imports");
      return { format: "PE32+ x64 Windows", imports };
    }
    const name = locate(data.readUInt32LE(p + 12), 1);
    const dll = cString(data, name.offset, name.end).toLowerCase();
    assert(allowedDlls.has(dll) || /^api-ms-win-[a-z0-9-]+\.dll$/.test(dll),
      "Unexpected DLL: " + dll);
    imports.push(dll);
  }
  throw new Error("Unterminated PE import directory");
}

// Diagnostics only: never rely on the layout of an unverified image for admission.
function markerLocation(data, offset) {
  const address = "0x" + offset.toString(16);
  if (data.readUInt16LE(0) !== 0x5a4d) return address;
  const h = data.readUInt32LE(0x3c);
  if (h + 24 > data.length || data.readUInt32LE(h) !== 0x4550) return address;
  const table = h + 24 + data.readUInt16LE(h + 20);
  const count = data.readUInt16LE(h + 6);
  if (count > 96 || table + 40 * count > data.length) return address;
  for (let p = table; p < table + 40 * count; p += 40) {
    const rel = offset - data.readUInt32LE(p + 20);
    if (rel < 0 || rel >= data.readUInt32LE(p + 16)) continue;
    const name = data.toString("latin1", p, p + 8).split("\0")[0];
    const section = /^\.[A-Za-z0-9]+$/.test(name) ? name : "section";
    return address + " (" + section + "+0x" + rel.toString(16) + ")";
  }
  return address;
}

function inspectExecutable(data, target) {
  assert(["darwin-arm64", "win32-x64"].includes(target), "Unsupported target");
  assert(data.length >= 256, "Truncated executable");
  const markers = /pyinstaller|_MEIPASS|libpython|pythonw?(?:\d+(?:\.\d+)*)?\.(?:exe|dll|framework|zip)|Py_Initialize|PyConfig_Init|base_library\.zip|__nuitka|python3?\s+-[cm]|\/bin\/python/i;
  const reject = (kind, offset) => assert.fail("Python runtime or packer marker: " + kind +
    " at " + markerLocation(data, offset));
  const cookie = data.indexOf(Buffer.from("4d45490c0b0a0b0e", "hex"));
  if (cookie >= 0) reject("MEI", cookie);
  // Only textual names are case-insensitive. Case-folding the four-byte
  // binary PYZ signature also matches addresses such as 0x00000001007a7970.
  for (const [encoding, start, width] of [["latin1", 0, 1], ["utf16le", 0, 2], ["utf16le", 1, 2]]) {
    const value = data.toString(encoding, start);
    const match = markers.exec(value);
    if (match) reject("name " + encoding, start + width * match.index);
    const index = value.indexOf("PYZ\0");
    if (index >= 0) {
      const offset = start + width * index;
      // Include bounded native context for distinguishing instruction/data collisions.
      const context = data.toString("hex", Math.max(0, offset - 12), offset + 16);
      reject("PYZ " + encoding + " [" + context + "]", offset);
    }
  }
  return target === "darwin-arm64" ? macho(data) : pe(data);
}

module.exports = { inspectExecutable };
