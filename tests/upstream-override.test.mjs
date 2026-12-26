import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import vm from "node:vm";

function element(dataset = {}) {
  const attributes = new Map();
  const classes = new Set();
  return {
    dataset,
    attributes,
    hidden: false,
    open: false,
    value: "",
    textContent: "",
    style: { setProperty() {} },
    classList: {
      add(...names) { names.forEach((name) => classes.add(name)); },
      remove(...names) { names.forEach((name) => classes.delete(name)); },
      toggle(name, force) {
        const next = force === undefined ? !classes.has(name) : Boolean(force);
        if (next) classes.add(name); else classes.delete(name);
        return next;
      },
      contains(name) { return classes.has(name); },
    },
    setAttribute(name, value) { attributes.set(name, String(value)); },
    getAttribute(name) { return attributes.get(name) ?? null; },
    removeAttribute(name) { attributes.delete(name); },
    matches() { return false; },
    closest(selector) { return selector === "[data-upstream-trigger]" ? this : null; },
    focus() {},
    select() {},
  };
}

async function upstreamHarness({ aiCove = true } = {}) {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const telemetrySource = await readFile(new URL("../src/telemetry.js", import.meta.url), "utf8");
  const connectionDomSource = await readFile(new URL("../src/connection-dom.js", import.meta.url), "utf8");
  const trigger = element({ upstreamTrigger: "" });
  const upstream = element({ state: "upstream" });
  const nonAiMarker = element({ upstreamNonAi: "" });
  const state = {
    serviceHealthy: true,
    configState: "managed",
    configMessage: "配置已生效",
    endpoint: "http://127.0.0.1:44175/v1",
    upstream: aiCove ? "https://api.ai-cove.com/v1" : "https://example.com/v1",
    originalUpstream: aiCove ? "https://api.ai-cove.com/v1" : "https://example.com/v1",
    aiCoveUpstream: aiCove,
    compressionEnabled: true,
    websocketEnabled: true,
    compressionVerified: true,
    websocketVerified: true,
    websocketZstdVerified: true,
    websocketState: "connected",
    provider: "custom",
    codexState: "active",
    recentRequests: [],
    trafficWindows: [],
    sessionNames: {},
    catalog: { models: [] },
    modelPolicy: { models: {}, defaultTransport: "auto" },
  };
  const calls = [];
  const listeners = new Map();
  const invoke = async (command, args) => {
    calls.push({ command, args });
    if (command === "get_app_status") return { ...state };
    return { ...state };
  };
  const selectors = new Map([
    ["[data-upstream-trigger]", trigger],
    ["[data-state=\"upstream\"]", upstream],
    ["[data-upstream-non-ai]", nonAiMarker],
  ]);
  const document = {
    hidden: false,
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) { listeners.set(type, handler); },
    querySelector(selector) { return selectors.get(selector) ?? null; },
    querySelectorAll(selector) {
      if (selector === "[data-state]") return [upstream];
      return [];
    },
    getElementById() { return null; },
  };
  const window = {
    __TAURI__: { core: { invoke } },
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval() {},
    matchMedia: () => ({ matches: false, addEventListener() {} }),
    requestAnimationFrame(callback) { callback(); },
  };
  vm.runInNewContext(telemetrySource, { window, document, Intl, Date, URL, Error, Set, Map, JSON, Math, Number, String, Array, Object, RegExp });
  vm.runInNewContext(connectionDomSource, { window, document, Intl, Date, URL, Error, Set, Map, JSON, Math, Number, String, Array, Object, RegExp });
  vm.runInNewContext(source, { window, document, Intl, Date, URL, Error, Set, Map, JSON, Math, Number, String, Array, Object, RegExp });
  await new Promise((resolve) => setImmediate(resolve));
  return {
    elements: { trigger, upstream, nonAiMarker },
    calls,
    view: () => document.body.dataset.configView,
    click(target, timeStamp = Date.now()) { listeners.get("click")?.({ target, timeStamp }); },
    keydown(target, key) { listeners.get("keydown")?.({ target, key, preventDefault() {} }); },
  };
}

test("实时页的上游入口只导航，不直接改写地址或认证", async () => {
  const harness = await upstreamHarness();
  harness.click(harness.elements.trigger);
  assert.equal(harness.view(), "upstreams");
  assert.equal(harness.calls.some(call => /set_api_key|set_upstream_override|persist_api_key|save_upstream/.test(call.command)), false);
});

test("非 AI Cove 上游显示标记，AI Cove 上游不显示标记", async () => {
  const nonAi = await upstreamHarness({ aiCove: false });
  assert.equal(nonAi.elements.nonAiMarker.hidden, false);
  const aiCove = await upstreamHarness({ aiCove: true });
  assert.equal(aiCove.elements.nonAiMarker.hidden, true);
});
