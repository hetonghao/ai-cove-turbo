import assert from "node:assert/strict";

// Use actual controls and the same IPC fixture as the transfer log. No local client files.
export async function checkLayout(page, snap) {
  const { width } = page.viewportSize();
  const read = (selector) => page.locator(selector);
  const settle = async () => {
    await page.evaluate(async () => {
      await document.fonts.ready;
      const transitions = document.getAnimations().filter((animation) => animation.id);
      await Promise.allSettled(transitions.map((animation) => animation.finished));
      await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    });
    const overflow = await page.evaluate(() => [...document.querySelectorAll(
      "html, .tab-panel:not([hidden]), .b-config-view:not([hidden]), .b-control, .b-prerequisite, .b-capability, .b-model-catalog__toolbar, .rt-line, .c-filters, .c-terminal__header, .b-skills__toolbar",
    )].filter((el) => el.clientWidth && el.scrollWidth > el.clientWidth + 1).map((el) => el.className));
    assert.deepEqual(overflow, []);
  };
  const switchView = async (view) => {
    await read('[role=tab][data-config-view="' + view + '"]').press("Enter");
    await settle();
  };
  const align = async (selector, edge) => {
    const values = await read(selector).evaluateAll((nodes, key) => nodes.map((el) => el.getBoundingClientRect()[key]), edge);
    assert.ok(values.length >= 2 && Math.max(...values) - Math.min(...values) <= 1, JSON.stringify({ selector, edge, values }));
  };
  await read("[data-candidate]").first().waitFor();
  await settle();
  const controls = ".b-model-catalog__toolbar :is(input, select, button):visible";
  await align(controls, "height");
  await align('[data-candidate-filter=endpoint], [data-routing-catalog] .rt-agent-filter', "top");
  if (width > 760) await align(controls, "top");
  const visibleEndpointLabels = () => read("[data-candidate] .rt-endpoint:visible").evaluateAll((items) =>
    items.filter((item) => item.scrollWidth > item.clientWidth + 1).map((item) => item.textContent),
  );
  assert.deepEqual(await visibleEndpointLabels(), []);
  await snap("catalog");
  await read('[data-rt="start-pick"]').press("Enter");
  await settle();
  assert.deepEqual(await visibleEndpointLabels(), []);
  assert.ok(await read("[data-candidate]").evaluateAll((rows) => rows.every((row) => {
    const bounds = row.getBoundingClientRect();
    const actions = row.querySelector(".b-model-row__actions").getBoundingClientRect();
    return actions.top >= bounds.top && actions.bottom <= bounds.bottom;
  })));
  await snap("pick");
  await read('[data-rt="cancel-pick"]').press("Enter");
  const picker = read("[data-routing-catalog] .rt-agent-filter");
  await picker.click();
  const options = read("#rt-agent-options");
  await options.waitFor();
  await align(controls, "height");
  await picker.press("Escape");
  assert.equal(await options.evaluate((menu) => menu.inert && menu.hidden), true);
  assert.equal(await picker.evaluate((button) => document.activeElement === button), true);
  await options.waitFor({ state: "hidden" });
  await read('[data-rt="discover"]').press("Enter");
  await read("[data-found] .rt-pick").first().waitFor();
  await align(".rt-dialog[open] .rt-toolbar :is(input, select, button)", "height");
  assert.equal(await read('[name="credential"]').count(), 0);
  assert.equal(await page.evaluate(() => window.agentTest.discovery), undefined);
  await snap("discovery");
  await page.keyboard.press("Escape");
  await read('[data-rt="discover"]').press("Enter");
  await read("[data-found] .rt-pick").first().waitFor();
  assert.equal(await page.evaluate(() => window.agentTest.calls.filter((c) => c === "discover_models").length), 2);
  await page.keyboard.press("Escape");
  await switchView("agents");
  await read('[data-action="restart-codex"]').filter({ hasText: "启动" }).waitFor();
  assert.equal(await read(".rt-agent .rt-status.managed").count(), 4);
  await align(".rt-agent .rt-status.managed", "right");
  await align(".rt-agent .rt-manage", "right");
  await snap("agents");
  await switchView("settings");
  await read('[data-action="toggle-dock"]').waitFor();
  await settle();
  assert.equal(await read(".b-config-status .state-indicator:visible").count(), 0);
  assert.equal(await read("[data-managed-agents] img").count(), 4);
  assert.deepEqual(await read("[data-strands]").evaluateAll((nodes) => nodes.map((item) => item.dataset.count)), ["5", "5"]);
  assert.equal(await read(".b-status-strands").getAttribute("aria-label"), "3/5 项已验证");
  await align(".b-control__toggle:visible", "right");
  await align(".b-control strong", "left");
  if (width > 800) await align(".b-capabilities, .b-controls", "bottom");
  await snap("settings");
  await switchView("skills");
  await snap("skills");
  await read('[data-tab="statistics"]').press("Enter");
  await settle();
  await align(".c-filters :is(select, .rt-agent-filter):visible", "height");
  await align(".c-filters, .c-readout", "right");
  if (width <= 980) await align(".c-filters, .c-readout", "left");
  await snap("statistics");
  await read('[data-tab="live"]').press("Enter");
  await read("[data-request-stream] tr").first().waitFor();
  await settle();
  if (width <= 800) await align(".c-sidebar--live, .c-terminal", "left");
  assert.ok(await read("[data-request-stream] tr").first().evaluate((row) => row.getBoundingClientRect().bottom <= innerHeight));
  await snap("live");
}
