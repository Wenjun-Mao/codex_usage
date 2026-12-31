// Check an actual offline file export, including :target and print rules.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { chromium } from "playwright-core";

async function inspect(root) {
  const browser = await chromium.launch({ args: ["--disable-background-networking", "--disable-sync",
    "--no-first-run", "--no-proxy-server", "--disable-extensions", "--use-mock-keychain"] });
  try {
    for (const width of [390, 1440]) {
      const page = await browser.newPage({ viewport: { width, height: 900 },
        offline: true, javaScriptEnabled: false, serviceWorkers: "block" });
      page.setDefaultTimeout(5000);
      const fits = async () => assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), width);
      await page.goto(pathToFileURL(join(root, "usage.html")).href);
      const usage = page.locator("#report-usage");
      const storage = page.locator("#report-task-storage");
      assert(await usage.isVisible() && !await storage.isVisible());
      assert(await usage.getByText("Project Transitions", { exact: true }).isVisible());
      await page.locator("[data-report-view-link=task-storage]").click();
      await storage.waitFor({ state: "visible" });
      assert(!await usage.isVisible());
      assert.equal(await storage.locator("tr[data-storage-tree-id]").count(), 2);
      assert(await storage.getByText("Archived", { exact: true }).isVisible());
      assert.equal(await storage.locator(".storage-bar-row").count(), 2);
      await fits();
      await page.locator("[data-report-view-link=usage]").click();
      await usage.waitFor({ state: "visible" });
      assert(!await storage.isVisible());
      await fits();
      await page.emulateMedia({ media: "print" });
      assert(await storage.isVisible() && await usage.isVisible());
      await page.close();
      console.log("offline export passed:", width);
    }
  } finally { await browser.close(); }
}

if (process.argv[2] === "--child") {
  await inspect(process.cwd());
} else {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "cu-local-")));
  try {
    const data = execFileSync(resolve(process.argv[2]), ["local"], { cwd: root, maxBuffer: 8 << 20 });
    writeFileSync(join(root, "usage.html"), data, { flag: "wx", mode: 0o600 });
    if (process.platform === "darwin") {
      const policy = "(version 1)(allow default)(deny network*)(deny file-write*)" +
        '(allow file-write* (subpath ' + JSON.stringify(root) + ') (literal "/dev/null"))';
      const browsers = process.env.PLAYWRIGHT_BROWSERS_PATH || join(process.env.HOME, "Library/Caches/ms-playwright");
      execFileSync("/usr/bin/sandbox-exec", ["-p", policy, process.execPath, fileURLToPath(import.meta.url), "--child"],
        { cwd: root, stdio: "inherit", timeout: 60000,
          env: { HOME: root, TMPDIR: root, PLAYWRIGHT_BROWSERS_PATH: browsers } });
    } else {
      await inspect(root);
    }
  } finally { rmSync(root, { recursive: true, force: true }); }
}
