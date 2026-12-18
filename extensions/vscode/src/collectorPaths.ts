import * as fs from "fs/promises";
import { constants } from "fs";
import * as os from "os";
import * as path from "path";

// Match Rust's Path::strip_prefix("~"): Windows accepts either separator.
export function resolveHomePath(
  value: string,
  environment: NodeJS.ProcessEnv = process.env,
  platform: NodeJS.Platform = process.platform,
): string {
  const windows = platform === "win32";
  const paths = windows ? path.win32 : path.posix;
  if (value === "~" || value.startsWith("~/") || (windows && value.startsWith("~\\"))) {
    const profile = (windows ? environment.USERPROFILE : environment.HOME)?.trim() || os.homedir();
    return paths.join(profile, value.slice(2));
  }
  return paths.resolve(value);
}

// Preserve the user's spelling for a missing home so setup can replace it.
// Only macOS's two known system aliases may precede a collector path.
async function inspect(location: string) {
  let current = path.parse(location).root;
  let info;
  for (const part of location.slice(current.length).split(path.sep).filter(Boolean)) {
    current = path.join(current, part);
    try {
      info = await fs.lstat(current, { bigint: true });
      if (info.isSymbolicLink()) {
        if (process.platform !== "darwin" || (current !== "/tmp" && current !== "/var")
            || path.resolve("/", await fs.readlink(current)) !== `/private${current}`) {
          throw new Error("Unexpected collector path alias.");
        }
        if (!(await fs.lstat("/private")).isDirectory()) throw new Error("Unexpected system directory.");
        current = `/private${current}`;
        info = await fs.lstat(current, { bigint: true });
        if (!info.isDirectory()) throw new Error("Unexpected system alias.");
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
      throw new Error("Cannot verify the local collector path. Check permissions and remove symbolic links.");
    }
  }
  return info;
}

export async function canonicalHome(value: string, environment: NodeJS.ProcessEnv = process.env): Promise<string> {
  const resolved = resolveHomePath(value, environment);
  const before = await inspect(resolved);
  if (!before || process.platform !== "darwin") return resolved;
  // realpath supplies the filesystem spelling; never fold two distinct names.
  const actual = await fs.realpath(resolved);
  const after = await inspect(actual);
  if (!before.isDirectory() || !after?.isDirectory() || before.dev !== after.dev || before.ino !== after.ino) {
    throw new Error("CODEX_HOME changed while verifying the selected directory.");
  }
  return actual;
}

export async function readCollectorFile(location: string): Promise<string> {
  const info = await inspect(path.resolve(location));
  if (!info) throw Object.assign(new Error("Missing collector file."), { code: "ENOENT" });
  if (!info.isFile() || info.nlink !== 1n) {
    throw new Error("Expected a regular collector file without links.");
  }
  const handle = await fs.open(location, constants.O_RDONLY | (constants.O_NOFOLLOW ?? 0));
  try {
    const opened = await handle.stat({ bigint: true });
    if (opened.dev !== info.dev || opened.ino !== info.ino || opened.nlink !== 1n) {
      throw new Error("Collector file changed while opening it.");
    }
    return await handle.readFile("utf8");
  } finally {
    await handle.close();
  }
}
