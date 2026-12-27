import assert from "node:assert/strict";

export async function installTransportFixture(page) {
  await page.addInitScript(() => {
    const { routing } = window.agentTest;
    const transportCapabilitiesByVersion = {};
    for (const app of routing.agents) {
      if (!app.native?.providers?.some((provider) => provider.route === "turbo")) continue;
      app.nativeVersion = "route-" + app.id;
      if (app.id !== "codex") continue;
      const capabilities = {};
      transportCapabilitiesByVersion[app.nativeVersion] = capabilities;
      for (const provider of app.native.providers) {
        if (provider.route !== "turbo") continue;
        for (const model of provider.models) {
          if (provider.formats[model] !== "openai_responses") continue;
          capabilities[model] = { allowed: true, http: true, transport: "http", reasonCode: "no_responses_websocket_channel" };
        }
      }
    }
    const series = [{ transport: "HTTP", result: "success", requests: 2779, rawBytes: 14_520_000_000, sentBytes: 3_340_000_000 }];
    const now = Date.now();
    const status = {
      configState: "managed", codexState: "waiting_start", compressionVerified: true,
      transportCapabilitiesByVersion, dockControlAvailable: true,
      trafficWindows: [{ minutes: 1440, bucketSeconds: 3600, currentPeriodStartMs: now,
        buckets: Array.from({ length: 24 }, (_, i) => ({ startMs: now - (23 - i) * 3600000, series: i === 23 ? series : [] })) }],
    };
    const settings = {
      set_compression: "compressionEnabled", set_websocket: "websocketEnabled",
      set_autostart: "autostartEnabled", set_dock_visible: "dockVisible",
    };
    window.agentTest.writes = [];
    const invoke = window.__TAURI__.core.invoke;
    window.__TAURI__.core.invoke = async (command, args) => {
      if (settings[command]) {
        const value = args.enabled ?? args.visible;
        window.agentTest.writes.push([command, value]);
        status[settings[command]] = value;
        return structuredClone(status);
      }
      const response = await invoke(command, args);
      return command === "get_app_status" ? { ...response, ...structuredClone(status) } : response;
    };
  });
}

export async function exercise(page, mode, snap) {
  assert.equal(mode, "transport");
  await page.locator('[data-config-view="agents"][role=tab]').click();
  const codex = page.locator("[data-codex-status]");
  await codex.waitFor();
  assert.equal(await codex.innerText(), "已接管");
  assert.equal(await codex.evaluate((node) => node.classList.contains("managed") && !node.classList.contains("warning")), true);
  assert.equal(await codex.evaluate((node) => node.previousElementSibling.textContent), "启动");
  await snap("codex");
  await page.locator('[data-config-view="settings"][role=tab]').click();
  await page.locator('[data-visible="websocket-no-models"]').waitFor();
  assert.equal(await page.locator('[data-visible="websocket-verification"]:visible').count(), 0);
  assert.equal(await page.locator('[data-state="activation-summary"]').innerText(), "HTTP 已生效");
  await page.locator('[data-managed-agents] img:visible').first().waitFor();
  assert.match(await page.locator("#rt-managed").textContent(), /Codex/);
  await snap("http");
  const writes = () => page.evaluate(() => window.agentTest.writes);
  const expected = [];
  for (const [name, command] of [["compression", "set_compression"], ["websocket", "set_websocket"], ["autostart", "set_autostart"], ["dock", "set_dock_visible"]]) {
    const control = page.locator('[data-action="toggle-' + name + '"]');
    const card = control.locator("..");
    assert.equal(await control.getAttribute("aria-pressed"), "true");
    for (const selector of ["strong", "small", ".b-control__icon", ".b-control__state"]) await card.locator(selector).click();
    assert.deepEqual(await writes(), expected);
    if (name === "compression") {
      await card.locator("[data-image-settings-open]").click();
      await page.locator("#image-settings-dialog[open]").waitFor();
      await page.keyboard.press("Escape");
      assert.deepEqual(await writes(), expected);
    }
    await control.click();
    expected.push([command, name === "dock"]);
    assert.equal(await control.getAttribute("aria-pressed"), "false");
    await control.press("Space");
    expected.push([command, name !== "dock"]);
    assert.equal(await control.getAttribute("aria-pressed"), "true");
    assert.deepEqual(await writes(), expected);
  }
  await page.locator('[data-tab="statistics"]').click();
  assert.equal(await page.locator('[data-stat="speed-gain"]').innerText(), "55.0% / 49.9%");
  await page.locator("#panel-statistics").evaluate((panel) => Promise.all(
    panel.getAnimations({ subtree: true }).filter((animation) => animation.id).map((animation) => animation.finished),
  ));
  const bounds = await page.locator(".c-filters").evaluate((form) => {
    const fields = Array.from(form.children, (field) => field.getBoundingClientRect());
    return { count: fields.length, rows: new Set(fields.map((r) => r.top)).size,
      rightGap: Math.abs(fields.at(-1).right - document.querySelector(".c-readout").getBoundingClientRect().right),
      fits: fields.every((r) => r.left >= 0 && r.right <= window.innerWidth) };
  });
  assert.equal(bounds.count, 4);
  assert.equal(bounds.rows, page.viewportSize().width <= 520 ? 2 : 1);
  assert.ok(bounds.fits && bounds.rightGap < 2, JSON.stringify(bounds));
  await snap("statistics");
  await page.locator('[data-filter="result"]').selectOption("error");
  assert.equal(await page.locator('[data-stat="speed-gain"]').innerText(), "— / —");
}
