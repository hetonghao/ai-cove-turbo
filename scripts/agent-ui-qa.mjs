import assert from "node:assert/strict";
import { createServer } from "node:http";
import { mkdir, readFile, realpath } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium, webkit } from "playwright";
import { install, exercise } from "../tests/e2e/routing-ui.mjs";
import { checkLayout } from "../tests/e2e/layout.mjs";
import { checkControls } from "../tests/e2e/controls.mjs";
import { checkBatch } from "../tests/e2e/batch.mjs";
import { checkReferences } from "../tests/e2e/references.mjs";

const mode = process.argv[2] ?? "assignment";
const browserName = process.env.TURBO_QA_BROWSER || "chromium";
assert.ok(["chromium", "webkit"].includes(browserName));
assert.ok(
  ["shell", "shell-conflict", "assignment", "conflict", "setup", "vault", "modes", "states", "traffic", "actions", "transport", "efforts", "layout", "controls", "batch", "references"].includes(mode),
);
const transport = mode === "transport" && await import("../tests/e2e/transport-settings.mjs");
const root = await realpath(fileURLToPath(new URL("../src/", import.meta.url)));
const evidence = path.resolve(process.env.E || ".omo/evidence/agent-routing", mode);
await mkdir(evidence, { recursive: true });
const origin = "http://127.0.0.1:41738";
const types = {
  ".html": "text/html",
  ".css": "text/css",
  ".js": "text/javascript",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".woff2": "font/woff2",
};
function listen(server) {
  return new Promise((resolve, reject) => server.once("error", reject).listen(41738, "127.0.0.1", resolve));
}
const server = createServer(async (req, res) => {
  try {
    const url = new URL(req.url, origin);
    const file = await realpath(
      path.join(root, url.pathname === "/" ? "index.html" : decodeURIComponent(url.pathname)),
    );
    const mime = types[path.extname(file)];
    if (!file.startsWith(root + path.sep) || !mime || req.method !== "GET") throw Error("Not found");
    const bytes = await readFile(file);
    res.writeHead(200, { "Content-Type": mime, "Cache-Control": "no-store" });
    res.end(bytes);
  } catch {
    res.writeHead(404);
    res.end();
  }
});
await listen(server);
let browser;
try {
  if (mode === "shell-conflict") {
    const second = createServer();
    await assert.rejects(listen(second), { code: "EADDRINUSE" });
  } else {
    assert.deepEqual(
      Buffer.from(await (await fetch(origin)).arrayBuffer()),
      await readFile(path.join(root, "index.html")),
    );
    browser = await ({ chromium, webkit })[browserName].launch({ headless: true });
    const widths = {
      layout: [1180, 360, 375, 520, 611, 640, 721, 768, 820, 821, 980, 1280],
      controls: [1180, 360, 768, 1280],
      batch: [1180, 360, 520, 768, 1280],
      references: [1180, 360, 520, 630, 768, 1280],
      states: [1180, 360],
      vault: [1180, 360, 768],
      actions: [1440, 390, 375, 360, 768, 1280],
    }[mode] ?? (["traffic", "transport", "efforts"].includes(mode)
      ? [1180, 360, 768, 1280]
      : [1440, 390, 375, 768, 1280]);
    for (const width of widths) {
      const context = await browser.newContext({
        viewport: { width, height: ["states", "traffic", "transport", "efforts", "layout", "controls"].includes(mode) ? 800 : width <= 390 ? 844 : 940 },
        colorScheme: width <= 390 ? "light" : "dark",
        reducedMotion: width <= 390 ? "reduce" : "no-preference",
      });
      const page = await context.newPage();
      const errors = [];
      page.setDefaultTimeout(5000);
      page.on("pageerror", (e) => errors.push(e.message));
      await context.route("**/*", (route) =>
        route
          .request()
          .url()
          .startsWith(origin + "/")
          ? route.continue()
          : route.abort(),
      );
      await page.addInitScript(install, mode);
      if (transport) await transport.installTransportFixture(page);
      const snap = async (name) => {
        if (name !== "failure") {
          await page
            .locator("img[data-brand]:visible")
            .evaluateAll((icons) => Promise.all(icons.map((icon) => icon.decode())));
        }
        await page.screenshot({ path: path.join(evidence, `${width}-${name}.png`), animations: "disabled" });
      };
      try {
        await page.goto(origin + (mode === "traffic" ? "/?tab=live" : "/?tab=config&view=catalog"));
        if (mode === "layout") await checkLayout(page, snap);
        else if (mode === "controls") await checkControls(page, snap);
        else if (mode === "batch") await checkBatch(page, snap);
        else if (mode === "references") await checkReferences(page, snap);
        else await (transport ? transport.exercise : exercise)(page, mode, snap);
        assert.deepEqual(errors, []);
        console.log(mode, width, "通过");
      } catch (error) {
        await snap("failure");
        console.error(errors);
        throw error;
      } finally {
        await context.close();
      }
    }
  }
} finally {
  await browser?.close();
  server.close();
}
