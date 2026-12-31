// Start the same local engines as the visual matrix. executablePath() can
// point to full Chromium when a headless run actually starts the shell.
import { createHash } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { chromium, firefox, webkit } from 'playwright-core';

const result = {};
for (const engine of [chromium, webkit, firefox]) {
  const server = await engine.launchServer({ host: '127.0.0.1', port: 0 });
  try {
    const browser = await engine.connect(server.wsEndpoint());
    try {
      const hash = createHash('sha256');
      for await (const part of createReadStream(server.process().spawnfile)) hash.update(part);
      result[engine.name()] = { sha256: hash.digest('hex'), version: browser.version() };
    } finally {
      await browser.close();
    }
  } finally {
    await server.close();
  }
}
console.log(JSON.stringify(result));
