import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import test from "node:test";
import vm from "node:vm";

const { matchedOperation } = createRequire(import.meta.url)("../src/agent-settings.js");

function element(dataset = {}) {
  const attributes = new Map();
  const classes = new Set();
  return {
    attributes,
    dataset,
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
    hidden: false,
    style: { setProperty() {} },
    setAttribute(name, value) { attributes.set(name, String(value)); },
    getAttribute(name) { return attributes.get(name) ?? null; },
    focus() {},
  };
}

function motionElement(dataset = {}, hidden = false) {
  const target = element(dataset);
  const animations = [];
  target.hidden = hidden;
  target.animate = (keyframes, options) => {
    const animation = {
      keyframes,
      options,
      id: options.id,
      cancelled: false,
      cancel() { this.cancelled = true; },
    };
    animations.push(animation);
    return animation;
  };
  target.getAnimations = () => animations;
  target.animations = animations;
  return target;
}

async function runApp(source, context) {
  const telemetrySource = await readFile(new URL("../src/telemetry.js", import.meta.url), "utf8");
  const connectionDomSource = await readFile(new URL("../src/connection-dom.js", import.meta.url), "utf8");
  vm.runInNewContext(telemetrySource, context);
  vm.runInNewContext(connectionDomSource, context);
  vm.runInNewContext(source, context);
}

async function catalogHarness({ context, failSave = false, failDiscovery = false, policyReason = null, freshStatus = false, capabilityOverrides = {}, models, discoveredModels = [], initialTab = "config", initialConfigView = "settings", differenceCounts = {}, codexContextLimits = {}, rootAvailable = false, rootFieldDigests = {}, deferCapabilityListen = false, failCapabilityListen = false, catalogProblem, catalogState } = {}) {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const catalog = {
    path: "/home/test/.codex/model-catalogs/ai_cove_turbo.json",
    context,
    differenceCounts,
    codexContextLimits,
    state: catalogState ?? (catalogProblem ? "error" : "owned"),
    sourcePath: "/home/test/models.json",
    models: [
      ...(models || [
        { slug: "alpha", displayName: "Alpha", description: "a", visibility: "list", priority: 1, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }, { effort: "high", description: "" }], defaultReasoningLevel: "high", inputModalities: ["text", "image"], supportsSearchTool: true, supportsParallelToolCalls: true, supportsImageDetailOriginal: true, useResponsesLite: true, serviceTiers: [{ id: "priority", name: "Fast", description: "" }] },
        { slug: "beta", displayName: "Beta", description: "b", visibility: "hide", priority: 2 },
      ]),
    ],
    changes: [],
    restartRequired: false,
    loaded: true,
    requestVerified: false,
    revision: "revision-1",
    problem: catalogProblem,
    metadata: {
      rootSourceType: "bundled_cli",
      rootCodexVersion: "0.42.0",
      rootSourceDigest: "abc1234567890fedcba9876543210",
      rootAvailable,
      rootFieldDigests,
      rootUnavailableReason: "root_catalog_unavailable",
      rootLastReadAt: "1730000000000",
      rootUnavailableAt: "1730000005000",
      rootLastSyncedAt: "2026-09-03T12:00:00Z",
    },
  };
  const status = {
    serviceHealthy: true,
    configState: "managed",
    codexState: "active",
    compressionVerified: true,
    catalog,
    modelPolicy: { defaultTransport: "auto", models: { beta: "http" }, reason: policyReason },
    transportCapabilities: {
      alpha: { transport: "websocket", reasonCode: "ok" },
      beta: { transport: "http", reasonCode: "no_responses_websocket_channel" },
      ...capabilityOverrides,
    },
  };
  const activationSummary = element({ state: "activation-summary" });
  const httpOnlyBadge = element({ visible: "websocket-no-models" });
  const websocketVerification = element({ visible: "websocket-verification" });
  const info = element({ modelCatalogInfo: "" });
  const list = element({ modelCatalogList: "" });
  list.scrollTop = 0;
  let domOrder = [];
  const domRows = new Map();
  const domRow = (slug) => {
    if (!domRows.has(slug)) {
      const target = element({ modelSlug: slug });
      target.parentNode = list;
      target.getBoundingClientRect = () => ({ top: domOrder.indexOf(slug) * 100, height: 100 });
      target.querySelector = () => ({ textContent: "" });
      domRows.set(slug, target);
    }
    return domRows.get(slug);
  };
  Object.defineProperty(list, "children", { get() { return domOrder.map(domRow); } });
  list.insertBefore = (source, reference) => {
    domOrder = domOrder.filter((slug) => slug !== source.dataset.modelSlug);
    const index = reference ? domOrder.indexOf(reference.dataset.modelSlug) : domOrder.length;
    domOrder.splice(index < 0 ? domOrder.length : index, 0, source.dataset.modelSlug);
  };
  let catalogRenders = 0;
  let catalogMarkup = "";
  Object.defineProperty(list, "innerHTML", {
    get() { return catalogMarkup; },
    set(value) {
      catalogMarkup = value;
      list.scrollTop = 0;
      domOrder = [...value.matchAll(/data-model-slug="([^"]+)"/g)].map(([, slug]) => slug);
      catalogRenders += 1;
    },
  });
  const message = element({ modelCatalogMessage: "" });
  const catalogActions = element({ modelCatalogActions: "" });
  catalogActions.hidden = true;
  const draftActions = element({ modelCatalogDraftActions: "" });
  draftActions.hidden = true;
  const editorError = element({ modelEditorError: "" });
  const editorForm = { addEventListener: (event, handler) => listeners.set(`editor-${event}`, handler) };
  const editorFields = new Map();
  const editorSources = new Map();
  const editorActions = new Map();
  const editorEfforts = element({ modelEfforts: "" });
  let editorEffortOptions = [];
  Object.defineProperty(editorEfforts, "innerHTML", {
    set(value) {
      editorEffortOptions = [...value.matchAll(/data-model-effort="([^"]+)"([^>]*)/g)].map(([, effort, attributes]) => ({ ...element({ modelField: "model-effort", modelEffort: effort }), type: "checkbox", checked: attributes.includes(" checked") }));
    },
    get() { return ""; },
  });
  editorEfforts.querySelectorAll = (selector) => selector === "[data-model-effort]" ? editorEffortOptions : [];
  const editorRoot = element({ modelEditor: "" });
  editorRoot.hidden = true;
  editorRoot.querySelector = (selector) => {
    const field = selector.match(/^\[data-model-field="([^"]+)"\]$/)?.[1];
    if (field) return editorFields.get(field) || null;
    const source = selector.match(/^\[data-model-source-for="([^"]+)"\]$/)?.[1];
    if (source) return editorSources.get(source) || null;
    if (selector === "[data-model-efforts]") return editorEfforts;
    if (selector === "[data-model-compact-hint]") return editorFields.get("compact-hint") || null;
    if (selector === "[data-window-preview]") return editorFields.get("preview");
    if (selector === "#model-window-preview") return editorFields.get("window");
    if (selector === '[data-action="use-model-windows"]') return editorFields.get("per-model");
    if (selector === "#model-context-help") return editorFields.get("context-help");
    const action = selector.match(/^\[data-model-editor-action="([^"]+)"\]$/)?.[1];
    if (action) return editorActions.get(action) || null;
    return null;
  };
  editorRoot.showModal = () => { editorRoot.open = true; };
  editorRoot.close = () => { editorRoot.open = false; };
  ["slug", "displayName", "description", "context-window", "reasoning-effort"].forEach((name) => {
    const field = element({ modelField: name });
    field.type = name === "context-window" ? "number" : "text";
    field.matches = (selector) => selector.includes(`[data-model-field="${name}"]`);
    editorFields.set(name, field);
  });
  editorFields.set("compact-hint", element({ modelCompactHint: "" }));
  editorFields.set("context-help", element());
  for (const key of ["preview", "window", "per-model"]) editorFields.set(key, element());
  const contextPresets = [256000, 512000, 1000000, 2000000].map((value) => {
    const target = element({ modelContextPreset: String(value) });
    target.closest = (selector) => selector === "[data-model-context-preset]" ? target : null;
    return target;
  });
  ["slug", "displayName", "description", "contextWindow", "maxContextWindow", "supportedReasoningLevels", "defaultReasoningLevel"].forEach((name) => editorSources.set(name, element({ modelSourceFor: name })));
  ["save", "undo"].forEach((name) => {
    const action = element({ modelEditorAction: name });
    action.closest = (selector) => selector === "[data-model-editor-action]" ? action : null;
    editorActions.set(name, action);
  });
  const editButton = element({ modelEdit: "" });
  editButton.closest = (selector) => selector === "[data-model-edit]" ? editButton : selector === "[data-model-slug]" ? row(editButton.dataset.modelSlug || "alpha") : null;
  const editorClose = element({ modelDialogClose: "editor" });
  editorClose.closest = (selector) => selector === "[data-model-dialog-close]" ? editorClose : null;
  const documentBody = element({ configView: "settings" });
  const discoveryRoot = element({ modelDiscovery: "" });
  discoveryRoot.hidden = true;
  discoveryRoot.showModal = () => { discoveryRoot.open = true; };
  discoveryRoot.close = () => { discoveryRoot.open = false; };
  const discoveryList = element({ modelDiscoveryList: "" });
  const discoverySummary = element({ modelDiscoverySummary: "" });
  const discoveryFilter = element({ modelDiscoveryFilter: "" });
  discoveryFilter.matches = (selector) => selector.includes("[data-model-discovery-filter]");
  const importAllAction = element({ action: "import-all-models" });
  importAllAction.closest = (selector) => selector === "[data-action]" ? importAllAction : null;
  const restartControl = element({ action: "restart-codex" });
  const repairControl = element({ action: "repair-model-catalog" });
  repairControl.hidden = true;
  repairControl.closest = (selector) => selector === "[data-action]" ? repairControl : null;
  const configViewButtons = ["settings", "catalog", "agents", "skills"].map((configView) => {
    const target = element({ configView });
    target.closest = (selector) => selector === '[data-config-view][role="tab"]' || selector === "[data-config-view]" ? target : null;
    return target;
  });
  const configViewPanels = ["settings", "catalog", "agents", "skills"].map((configView) => {
    const panel = motionElement({ configViewPanel: configView });
    const rows = Array.from({ length: 8 }, () => motionElement());
    panel.clientWidth = 980;
    panel.querySelectorAll = () => rows;
    panel.getAnimations = (options) => options?.subtree
      ? panel.animations.concat(rows.flatMap((row) => row.animations))
      : panel.animations;
    return panel;
  });
  const actions = ["save-model-settings", "undo-model-settings", "open-config", "keep-global-window", "use-model-windows"].map((action) => {
    const target = element({ action });
    target.closest = (selector) => selector === "[data-config-view]" ? documentBody : selector === "[data-action]" ? target : null;
    return target;
  });
  const menuActions = ["create-model", "discover-models"].map((action) => {
    const target = element({ action });
    target.closest = (selector) => selector === "[data-action]" ? target : null;
    return target;
  });
  restartControl.closest = (selector) => selector === "[data-config-view]" ? documentBody : selector === "[data-action]" ? restartControl : null;
  actions.push(...menuActions, restartControl);
  actions.push(repairControl);
  actions.push(importAllAction);
  const notice = element(), summary = element(), detail = element(), choices = element();
  const selectors = new Map([
    ["[data-context-notice]", notice], ["[data-context-summary]", summary],
    ["[data-context-detail]", detail], ["[data-context-choices]", choices],
    ["[data-model-catalog-info]", info],
    ["[data-model-catalog-list]", list],
    ["[data-model-catalog-message]", message],
    ["[data-action='repair-model-catalog']", repairControl],
    ["[data-action='discover-models']", menuActions[1]],
    ["[data-model-catalog-actions]", catalogActions],
    ["[data-model-catalog-draft-actions]", draftActions],
    ["[data-model-editor]", editorRoot],
    ["[data-model-editor-form]", editorForm],
    ["[data-model-editor] h2", element()],
    ["[data-model-editor-summary]", element()],
    ["[data-model-editor-error]", editorError],
    ["[data-model-discovery]", discoveryRoot],
    ["[data-model-discovery-list]", discoveryList],
    ["[data-model-discovery-summary]", discoverySummary],
    ["[data-model-discovery-filter]", discoveryFilter],
    ["[data-action=\"import-all-models\"]", importAllAction],
  ]);
  const listeners = new Map();
  const calls = [];
  const tauriListeners = new Map();
  const windowListeners = new Map();
  const intervalDelays = [];
  let unlistenCalls = 0;
  let resolveCapabilityListen;
  let nextStatusDelay;
  let tick;
  const invoke = async (command, args) => {
    calls.push({ command, args });
    if (command === "get_app_status") {
      if (nextStatusDelay) {
        const snapshot = structuredClone(status);
        const delay = nextStatusDelay;
        nextStatusDelay = null;
        await delay;
        return snapshot;
      }
      return freshStatus ? structuredClone(status) : status;
    }
    if (command === "choose_context_window") {
      if (args.expectedWindow !== status.catalog.context.globalWindow) throw new Error("配置已变化");
      const context = { ...status.catalog.context, mode: args.perModel ? "perModel" : "global" };
      if (args.perModel) context.globalWindow = null;
      status.catalog = { ...status.catalog, context, restartRequired: args.perModel, loaded: !args.perModel };
      return status.catalog;
    }
    if (command === "repair_model_catalog") {
      status.catalog = {
        ...status.catalog,
        state: "owned",
        problem: null,
        models: discoveredModels,
        revision: "repaired",
        restartRequired: true,
        loaded: false,
      };
      return status.catalog;
    }
    if (command === "update_model_catalog") {
      if (failSave) throw new Error("save failed");
      return { ...catalog, models: args.updates, restartRequired: true, loaded: false, revision: "revision-2" };
    }
    if (command === "discover_model_catalog") {
      if (failDiscovery) throw new Error("discovery failed");
      return { models: discoveredModels, scope: "current_key", sourceVersion: "preview" };
    }
    if (command === "save_model_settings") {
      if (failSave) throw new Error("save failed");
      if (args.models.some((model) => !model.contextWindow || !model.maxContextWindow || !model.supportedReasoningLevels?.length || Number(model.autoCompactTokenLimit) > Number(model.contextWindow) * 0.9)) throw new Error("invalid context settings rejected");
      const removed = new Set(args.removeSlugs || []);
      const models = status.catalog.models.filter((model) => !removed.has(model.slug)).map((model) => args.models.find((candidate) => candidate.slug === model.slug) || model);
      models.push(...args.models.filter(({ slug }) => !models.some((model) => model.slug === slug)));
      return { catalog: { ...status.catalog, models, restartRequired: true, loaded: false, revision: "revision-2" }, modelPolicy: args.policy };
    }
    if (command === "update_model_policy") {
      if (failSave) throw new Error("policy save failed");
      return args.update;
    }
    return { ...catalog, state: command === "restore_model_catalog" ? "restored" : "owned" };
  };
  const document = {
    hidden: false,
    readyState: "complete",
    body: documentBody,
    addEventListener(type, handler) { listeners.set(type, handler); },
    querySelector(selector) { return selectors.get(selector) ?? null; },
    querySelectorAll(selector) {
      if (selector === "[data-state]") return [activationSummary];
      if (selector === "[data-visible]") return [httpOnlyBadge, websocketVerification];
      if (selector === "[data-action]") return actions;
      if (selector === '[data-config-view][role="tab"]') return configViewButtons;
      if (selector === "[data-config-view-panel]") return configViewPanels;
      if (selector === "[data-model-slug]") return domOrder.map(domRow);
      return [];
    },
  };
  let differences;
  let skillsActive = false;
  const window = {
    __TAURI__: { core: { invoke }, event: { async listen(name, handler) {
      if (failCapabilityListen) throw new Error("listen unavailable");
      tauriListeners.set(name, handler);
      const unlisten = () => { unlistenCalls += 1; tauriListeners.delete(name); };
      if (deferCapabilityListen) return new Promise((resolve) => { resolveCapabilityListen = () => resolve(unlisten); });
      return unlisten;
    } } },
    TurboCatalogDifferences: { bind(options) { differences = options; } },
    TurboSkills: { activate(active) { skillsActive = active; } },
    location: { href: `tauri://localhost/?tab=${initialTab}&view=${initialConfigView}` },
    history: { replaceState(_state, _title, url) { window.location.href = String(url); } },
    addEventListener(name, handler) { windowListeners.set(name, handler); },
    setInterval(handler, delay) { tick = handler; intervalDelays.push(delay); return intervalDelays.length; },
    matchMedia: () => ({ matches: false }),
  };
  await runApp(source, { document, window, URL, Intl, Error });
  await new Promise((resolve) => setImmediate(resolve));
  calls.length = 0;
  const row = (slug) => element({ modelSlug: slug });
  return {
    calls,
    notice, summary, detail, choices,
    setContext(value) { status.catalog = { ...status.catalog, context: value }; },
    differences,
    editorOpen() { return editorRoot.open; },
    async setCapabilities(capabilities) {
      status.transportCapabilities = capabilities;
      await tick?.();
      await new Promise((resolve) => setImmediate(resolve));
    },
    async emitCapabilities(capabilities, count = 1) {
      status.transportCapabilities = capabilities;
      for (let index = 0; index < count; index += 1) tauriListeners.get("turbo-capabilities-changed")?.({ payload: null });
      await new Promise((resolve) => setImmediate(resolve));
    },
    async holdStatusRefresh() {
      let release;
      nextStatusDelay = new Promise((resolve) => { release = resolve; });
      const running = tick?.();
      await new Promise((resolve) => setImmediate(resolve));
      return async () => { release(); await running; await new Promise((resolve) => setImmediate(resolve)); };
    },
    pagehide() { windowListeners.get("pagehide")?.(); },
    async resolveCapabilityListen() { resolveCapabilityListen?.(); await new Promise((resolve) => setImmediate(resolve)); },
    unlistenCalls() { return unlistenCalls; },
    intervalDelays() { return intervalDelays; },
    skillsActive() { return skillsActive; },
    setHidden(hidden) {
      document.hidden = hidden;
      listeners.get("visibilitychange")?.();
    },
    activationSummary,
    httpOnlyBadge,
    websocketVerification,
    info,
    list,
    message,
    catalogRenders() { return catalogRenders; },
    catalogMarkup() { return catalogMarkup; },
    async click(action) {
      listeners.get("click")?.({ target: actions.find((target) => target.dataset.action === action) });
      await new Promise((resolve) => setImmediate(resolve));
    },
    async deleteModel(slug) {
      const rowTarget = row(slug);
      const trigger = element({ action: "delete-model", modelDelete: "" });
      trigger.closest = (selector) => selector === "[data-action]" || selector === "[data-model-delete]" || selector === "[data-model-delete], [data-model-delete-popover]" ? trigger : selector === "[data-model-slug]" ? rowTarget : null;
      listeners.get("click")?.({ target: trigger });
      await new Promise((resolve) => setImmediate(resolve));
      const confirm = element({ action: "confirm-model-delete" });
      confirm.closest = (selector) => selector === "[data-action]" ? confirm : null;
      listeners.get("click")?.({ target: confirm });
      await new Promise((resolve) => setImmediate(resolve));
    },
    editModel(slug = "alpha") {
      editButton.dataset.modelSlug = slug;
      listeners.get("click")?.({ target: editButton });
    },
    closeEditor() {
      listeners.get("click")?.({ target: editorClose });
    },
    async saveEditor() {
      listeners.get("editor-submit")({ preventDefault() {} });
      await new Promise((resolve) => setImmediate(resolve));
    },
    clickEditorUndo() {
      listeners.get("click")?.({ target: editorActions.get("undo") });
    },
    editorActionDisabled(name) { return editorActions.get(name)?.disabled; },
    editorField(name) { return editorFields.get(name); },
    effortOption(name) { return editorEffortOptions.find((option) => option.dataset.modelEffort === name); },
    inputEditor(name, value) {
      const field = editorFields.get(name);
      if (value !== undefined) field.value = String(value);
      listeners.get("input")?.({ target: field });
    },
    clickContextPreset(value) {
      const target = contextPresets.find((preset) => preset.dataset.modelContextPreset === String(value));
      listeners.get("click")?.({ target });
    },
    editorSource(name) { return editorSources.get(name); },
    editorError() { return editorError.textContent || ""; },
    selectConfigView(view) {
      listeners.get("click")?.({ target: configViewButtons.find((target) => target.dataset.configView === view) });
    },
    keydownConfig(key) {
      const current = configViewButtons.find((target) => target.getAttribute("aria-selected") === "true") || configViewButtons[0];
      listeners.get("keydown")?.({ key, target: current, preventDefault() {} });
    },
  configView() { return configViewButtons.find((target) => target.getAttribute("aria-selected") === "true")?.dataset.configView; },
    bodyConfigView() { return document.body.dataset.configView; },
    configPanelHidden(view) { return configViewPanels.find((target) => target.dataset.configViewPanel === view)?.hidden; },
    configPanelAnimations(view) { return configViewPanels.find((panel) => panel.dataset.configViewPanel === view).animations; },
    configRowAnimations(view) {
      return configViewPanels.find((panel) => panel.dataset.configViewPanel === view)
        .getAnimations({ subtree: true }).filter((animation) => animation.options.delay > 0);
    },
    url() { return window.location.href; },
    drag(from, to) {
      const handle = { closest: (selector) => selector === "[data-model-slug]" ? row(from) : null };
      listeners.get("dragstart")?.({ target: { closest: (selector) => selector === "[data-model-drag-handle]" ? handle : null }, dataTransfer: { setData() {}, effectAllowed: "" } });
      listeners.get("drop")?.({ target: { closest: () => row(to) }, preventDefault() {} });
      listeners.get("dragend")?.({});
    },
    dragRow(from, to) {
      listeners.get("dragstart")?.({ target: { closest: (selector) => selector === "[data-model-slug]" ? row(from) : null }, dataTransfer: { setData() {}, effectAllowed: "" } });
      listeners.get("drop")?.({ target: { closest: () => row(to) }, preventDefault() {} });
    },
    liveDrag(from, to) {
      const handle = { closest: (selector) => selector === "[data-model-slug]" ? domRow(from) : null };
      listeners.get("dragstart")?.({ target: { closest: (selector) => selector === "[data-model-drag-handle]" ? handle : null }, dataTransfer: { setData() {}, effectAllowed: "" } });
      listeners.get("dragover")?.({ target: { closest: () => domRow(to) }, clientY: domRow(to).getBoundingClientRect().top + 75, preventDefault() {} });
      const during = [...domOrder];
      const targetHighlighted = domRow(to).classList.contains("is-drop-target");
      listeners.get("drop")?.({ target: { closest: () => domRow(to) }, preventDefault() {} });
      const after = [...domOrder];
      listeners.get("dragend")?.({});
      return { during, targetHighlighted, after };
    },
    pointerDrag(from, to) {
      const source = domRow(from);
      const target = domRow(to);
      const handle = { closest: (selector) => selector === "[data-model-slug]" ? source : null };
      listeners.get("pointerdown")?.({ button: 0, pointerId: 1, clientX: 10, clientY: 10, target: { closest: (selector) => selector === "[data-model-drag-handle]" ? handle : null }, preventDefault() {} });
      listeners.get("pointermove")?.({ pointerId: 1, clientX: 20, clientY: 20, target: { closest: (selector) => selector === "[data-model-slug]" ? target : null }, preventDefault() {} });
      const during = [...domOrder];
      const targetHighlighted = target.classList.contains("is-drop-target");
      listeners.get("pointerup")?.({ pointerId: 1, clientX: 20, clientY: 20 });
      return { during, targetHighlighted, after: [...domOrder] };
    },
    toggleVisibility(slug) {
      const button = { closest: (selector) => selector === "[data-config-view]" ? documentBody : selector === "[data-model-visibility-toggle]" ? button : selector === "[data-model-slug]" ? row(slug) : null, setAttribute() {}, title: "", innerHTML: "" };
      listeners.get("click")?.({ target: { closest: (selector) => selector === "[data-config-view]" ? documentBody : selector === "[data-model-visibility-toggle]" ? button : null } });
    },
    disabled(action) { return actions.find((target) => target.dataset.action === action)?.disabled; },
    visible(action) { return actions.find((target) => target.dataset.action === action)?.hidden === false; },
    catalogActionsVisible() { return catalogActions.hidden === false; },
    draftActionsVisible() { return draftActions.hidden === false; },
    restartRequired() { return restartControl.dataset.required === "true"; },
    restartVisible() { return restartControl.hidden === false; },
    catalogState() { return status.catalog.state; },
    order() { return [...domOrder]; },
    async tick() {
      await tick?.();
      await new Promise((resolve) => setImmediate(resolve));
    },
    setCatalogModels(models) {
      status.catalog = { ...status.catalog, models };
    },
    setCatalogConflict() {
      status.catalog = { ...status.catalog, state: "conflict", problem: { canRepair: false, message: "目录冲突" } };
    },
    setScrollTop(value) { list.scrollTop = value; },
    scrollTop() { return list.scrollTop; },
    discoveryFilter() { return discoveryFilter; },
    discoveryList() { return discoveryList; },
    discoverySummary() { return discoverySummary; },
    async inputDiscoveryFilter(value) {
      discoveryFilter.value = value;
      listeners.get("input")?.({ target: discoveryFilter });
    },
    selectDiscovered(slug) {
      const target = element({ modelChoice: slug });
      target.checked = true;
      target.matches = (selector) => selector.includes("[data-model-choice]");
      listeners.get("change")({ target });
    },
    async importDiscovered(slug) {
      const button = element({ modelImport: slug });
      button.closest = (selector) => selector === "[data-model-import]" ? button : null;
      listeners.get("click")?.({ target: button });
      await new Promise((resolve) => setImmediate(resolve));
    },
  };
}

test("进入配置页即激活 Skills 加载，无需选中 Skills 标签", async () => {
  for (const initialConfigView of ["settings", "catalog", "agents", "skills"]) {
    const harness = await catalogHarness({ initialConfigView });
    assert.equal(harness.skillsActive(), true, initialConfigView);
    harness.setHidden(true);
    assert.equal(harness.skillsActive(), false);
    harness.setHidden(false);
    assert.equal(harness.skillsActive(), true);
  }
  const harness = await catalogHarness({ initialTab: "live" });
  assert.equal(harness.skillsActive(), false);
  await harness.click("open-config");
  assert.equal(harness.configView(), "settings");
  assert.equal(harness.skillsActive(), true);
});

test("配置工作区通过顶部 Tab 切换并同步 URL 与键盘状态", async () => {
  const harness = await catalogHarness();
  assert.equal(harness.configView(), "settings");
  assert.equal(harness.bodyConfigView(), "settings");
  assert.equal(harness.configPanelHidden("settings"), false);
  assert.equal(harness.configPanelHidden("catalog"), true);

  harness.selectConfigView("catalog");
  assert.equal(harness.configView(), "catalog");
  assert.equal(harness.bodyConfigView(), "catalog");
  assert.equal(harness.configPanelHidden("settings"), true);
  assert.equal(harness.configPanelHidden("catalog"), false);
  assert.match(harness.url(), /view=catalog/);

  harness.keydownConfig("ArrowLeft");
  assert.equal(harness.configView(), "settings");
  harness.keydownConfig("End");
  assert.equal(harness.configView(), "skills");
  harness.keydownConfig("ArrowLeft");
  assert.equal(harness.configView(), "agents");
  harness.keydownConfig("ArrowLeft");
  assert.equal(harness.configView(), "catalog");
});

test("配置面板切换可中断，同一标签和状态刷新不重播动画", async () => {
  const harness = await catalogHarness({ initialConfigView: "catalog" });
  const catalog = harness.configPanelAnimations("catalog");
  const skills = harness.configPanelAnimations("skills");
  assert.equal(catalog.length, 0);

  harness.selectConfigView("skills");
  assert.match(skills[0].keyframes[0].transform, /translate3d\(76px, 0, -64px\) rotateY\(5deg\)/);
  const rows = harness.configRowAnimations("skills");
  assert.deepEqual(rows.map((animation) => animation.options.delay), [24, 48, 72, 96, 120, 144]);
  assert.ok(rows.every(({ keyframes }) => parseFloat(keyframes[0].translate) <= 16), "Skills 进场位移应落在窄窗口的列表留白内");
  harness.keydownConfig("ArrowLeft");
  assert.equal(skills[0].cancelled, true);
  assert.ok(rows.every((animation) => animation.cancelled));
  assert.equal(harness.configView(), "agents");
  harness.selectConfigView("catalog");
  assert.match(catalog[0].keyframes[0].transform, /translate3d\(-76px, 0, -64px\) rotateY\(-5deg\)/);

  harness.selectConfigView("catalog");
  await harness.setCapabilities({});
  assert.equal(catalog.length, 1);
  assert.equal(catalog[0].cancelled, false);
  assert.equal(harness.configRowAnimations("catalog").length, 6);
});

test("查看配置始终打开运行偏好工作区", async () => {
  const harness = await catalogHarness({ initialConfigView: "catalog" });
  assert.equal(harness.configView(), "catalog");

  await harness.click("open-config");

  assert.equal(harness.configView(), "settings");
  assert.equal(harness.bodyConfigView(), "settings");
  assert.equal(harness.configPanelHidden("settings"), false);
  assert.equal(harness.configPanelHidden("catalog"), true);
  assert.match(harness.url(), /view=settings/);
});

test("模型候选保存、撤销、拖拽和失败恢复走真实命令边界", async () => {
  const saved = await catalogHarness();
  assert.equal(saved.disabled("save-model-settings"), true);
  assert.equal(saved.disabled("undo-model-settings"), true);
  assert.equal(saved.visible("save-model-settings"), false);
  assert.equal(saved.visible("undo-model-settings"), false);
  assert.equal(saved.catalogActionsVisible(), false);
  assert.equal(saved.draftActionsVisible(), false);
  assert.equal(saved.info.title, undefined);
  assert.match(saved.info.dataset.tooltip, /模型候选源文件：\/home\/test\/\.codex\/model-catalogs\/ai_cove_turbo\.json/);
  assert.match(saved.info.dataset.tooltip, /根目录来源：Codex 内置目录/);
  assert.match(saved.info.dataset.tooltip, /Codex 版本：0\.42\.0/);
  assert.doesNotMatch(saved.info.dataset.tooltip, /根目录摘要/);
  saved.dragRow("alpha", "beta");
  assert.equal(saved.disabled("save-model-settings"), true);
  saved.toggleVisibility("alpha");
  saved.drag("alpha", "beta");
  assert.equal(saved.disabled("save-model-settings"), false);
  assert.equal(saved.visible("save-model-settings"), true);
  assert.equal(saved.visible("undo-model-settings"), true);
  assert.equal(saved.catalogActionsVisible(), true);
  assert.equal(saved.draftActionsVisible(), true);
  await saved.click("save-model-settings");
  const save = saved.calls.find((call) => call.command === "update_model_catalog");
  assert.deepEqual(save.args.updates.map(({ slug, visibility, priority }) => ({ slug, visibility, priority })), [
    { slug: "beta", visibility: "hide", priority: 1 },
    { slug: "alpha", visibility: "hide", priority: 2 },
  ]);
  assert.equal(save.args.expectedRevision, "revision-1");
  assert.equal(saved.restartVisible(), true);
  assert.equal(saved.restartRequired(), true);
  assert.equal(saved.visible("save-model-settings"), false);
  assert.equal(saved.visible("undo-model-settings"), false);
  assert.equal(saved.catalogActionsVisible(), false);
  assert.equal(saved.draftActionsVisible(), false);

  const cancelled = await catalogHarness();
  cancelled.toggleVisibility("alpha");
  await cancelled.click("undo-model-settings");
  assert.equal(cancelled.disabled("save-model-settings"), true);
  assert.equal(cancelled.visible("save-model-settings"), false);
  assert.equal(cancelled.visible("undo-model-settings"), false);
  assert.equal(cancelled.catalogActionsVisible(), false);
  assert.equal(cancelled.draftActionsVisible(), false);
  await cancelled.click("save-model-settings");
  const cancelledSave = cancelled.calls.find((call) => call.command === "update_model_catalog");
  assert.equal(cancelledSave, undefined);

  const failed = await catalogHarness({ failSave: true });
  failed.toggleVisibility("alpha");
  await failed.click("save-model-settings");
  assert.match(failed.list.innerHTML, /data-model-visibility-toggle/);
  await failed.tick();
  assert.equal(failed.disabled("save-model-settings"), false);
});

test("确认删除模型候选后列表移除目标并向后端传递删除意图", async () => {
  // Given: 目录中有两个完整模型候选，删除其中一个不会触发能力校验错误。
  const harness = await catalogHarness({
    models: [
      { slug: "alpha", displayName: "Alpha", description: "a", visibility: "list", priority: 1, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
      { slug: "beta", displayName: "Beta", description: "b", visibility: "list", priority: 2, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
    ],
  });

  // When: 用户打开删除确认并点击确认。
  await harness.deleteModel("alpha");

  // Then: 保存请求明确移除 alpha，且当前列表只剩 beta。
  const save = harness.calls.find((call) => call.command === "save_model_settings");
  assert.ok(save, JSON.stringify(harness.calls));
  assert.equal(JSON.stringify(save.args.removeSlugs), JSON.stringify(["alpha"]));
  assert.doesNotMatch(harness.catalogMarkup(), /data-model-slug="alpha"/);
  assert.match(harness.catalogMarkup(), /data-model-slug="beta"/);
});

test("没有旧冲突标记的模型也能从候选行进入差异清单", async () => {
  const harness = await catalogHarness({ differenceCounts: {alpha: 3}, rootAvailable:true });
  const rows = harness.catalogMarkup().split('<article').slice(1);
  assert.match(rows.find(r => r.includes('data-model-slug="alpha"')), /<button[^>]*data-model-differences="alpha"[^>]*aria-label="查看 Alpha 的 3 项差异"[^>]*>/);
  assert.doesNotMatch(rows.find(r => r.includes('data-model-slug="beta"')), /data-model-differences/);
});

test("根目录移除模型显示红色感叹号并保留可删除入口", async () => {
  const harness = await catalogHarness({
    rootAvailable: true,
    models: [
      { slug: "removed", displayName: "Removed", description: "r", visibility: "list", priority: 1, rootMissing: true, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
      { slug: "preset", displayName: "Preset", description: "p", visibility: "list", priority: 2, rootPresence: true, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
    ],
  });

  const markup = harness.catalogMarkup();
  assert.match(markup, /b-model-row__root-status[^>]*aria-label="Codex 新版本已删除此模型，建议用户删除"/);
  assert.match(markup, /data-model-slug="removed"[\s\S]*?data-model-delete[^>]*aria-label="删除 Removed"(?![^>]*disabled)/);
  assert.match(markup, /data-model-slug="preset"[\s\S]*?data-model-delete[^>]*disabled[^>]*aria-disabled="true"[^>]*aria-label="此模型为 Codex 预设模型，暂不支持删除"/);
});

test("根目录不可用时不误报移除模型或禁用删除", async () => {
  const harness = await catalogHarness({
    models: [
      { slug: "gemini-3.8-flash", displayName: "gemini-3.8-flash", description: "g", visibility: "list", priority: 1, rootMissing: true, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
      { slug: "grok-4.6", displayName: "grok-4.6", description: "g", visibility: "list", priority: 2, rootPresence: true, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
    ],
  });

  const markup = harness.catalogMarkup();
  assert.doesNotMatch(markup, /b-model-row__root-status/);
  assert.match(markup, /data-model-slug="gemini-3\.8-flash"[\s\S]*?data-model-delete(?![^>]*disabled)/);
  assert.match(markup, /data-model-slug="grok-4\.6"[\s\S]*?data-model-delete(?![^>]*disabled)/);
});

test("禁用删除按钮使用标准 data-tooltip 而不是原生 title", async () => {
  const html = await readFile(new URL("../src/index.html", import.meta.url), "utf8");
  const app = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const css = await readFile(new URL("../src/styles.css", import.meta.url), "utf8");

  assert.match(app, /b-model-row__delete-hint/);
  assert.match(app, /data-tooltip=\"' \+ escapeHtml\(deleteLabel\)/);
  assert.match(css, /\.b-model-row__delete-hint\[data-tooltip\]::after/);
  assert.match(css, /\.b-model-row__delete-hint\[data-tooltip\]:hover::after/);
  assert.match(css, /\.b-model-row__delete-hint\[data-tooltip\]:focus-visible::after/);
  assert.match(html, /data-routing-catalog/);
});

test("模型候选区将根目录来源和读取生命周期收进信息提示", async () => {
  const harness = await catalogHarness();
  const tooltip = harness.info.dataset.tooltip;
  assert.match(tooltip, /根目录来源：Codex 内置目录/);
  assert.match(tooltip, /Codex 版本：0\.42\.0/);
  assert.match(tooltip, /最近读取：/);
  assert.match(tooltip, /最近成功同步：/);
  assert.match(tooltip, /根目录状态：不可用：root_catalog_unavailable/);
  assert.doesNotMatch(tooltip, /根目录摘要/);
  assert.doesNotMatch(tooltip, /abc123456789/);
});

test("差异清单能找回已关闭的编辑草稿，处理后仍提示未保存的列表", async () => {
  const harness = await catalogHarness({ initialConfigView: "catalog" });
  const { getDraft } = harness.differences;
  assert.equal(getDraft(), null);
  harness.toggleVisibility("alpha");
  harness.editModel();
  harness.inputEditor("displayName", "保留我的草稿");
  harness.closeEditor();
  const draft = getDraft();
  assert.match(draft.message, /alpha.*保存.*撤销修改/);
  draft.resume();
  assert.equal(harness.editorOpen(), true);
  assert.equal(harness.editorField("displayName").value, "保留我的草稿");
  harness.clickEditorUndo();
  harness.closeEditor();
  assert.match(getDraft().message, /列表.*保存.*撤销/);
  await harness.click("undo-model-settings");
  assert.equal(getDraft(), null);
  assert.ok(!harness.calls.some(({ command }) => /save_model_settings|update_model_catalog/.test(command)));
});

test("模型弹窗保存独立于列表草稿并保留原上下文", async () => {
  const harness = await catalogHarness();
  harness.toggleVisibility("alpha");
  harness.editModel();
  assert.equal(harness.editorField("context-window").value, "200000");
  harness.inputEditor("displayName", "Alpha updated");
  harness.closeEditor();
  harness.editModel();
  assert.equal(harness.editorField("displayName").value, "Alpha updated");
  harness.editorField("displayName").value = "discarded";
  harness.clickEditorUndo();
  assert.equal(harness.editorField("displayName").value, "Alpha");
  harness.editorField("displayName").value = "Alpha updated";
  await harness.saveEditor();

  const save = harness.calls.find((call) => call.command === "save_model_settings");
  const savedAlpha = save.args.models.find((model) => model.slug === "alpha");
  assert.equal(savedAlpha.displayName, "Alpha updated");
  assert.equal(savedAlpha.contextWindow, 200000);
  assert.equal(savedAlpha.visibility, "list");
  assert.deepEqual(JSON.parse(JSON.stringify(save.args.policy)), { defaultTransport: "auto", models: {} });
  assert.equal(harness.disabled("save-model-settings"), false);
  await harness.click("save-model-settings");
  const listSave = harness.calls.find((call) => call.command === "update_model_catalog");
  assert.deepEqual(JSON.parse(JSON.stringify(listSave.args.updates)), [
    { slug: "alpha", visibility: "hide", priority: 1 },
    { slug: "beta", visibility: "hide", priority: 2 },
  ]);
  assert.equal(harness.calls.some((call) => call.command === "update_model_policy"), false);
});

test("旧的不完整模型只改展示字段时保留兼容保存路径", async () => {
  const harness = await catalogHarness();
  harness.editModel("beta");
  harness.editorField("displayName").value = "Beta updated";
  await harness.saveEditor();

  const presentationSave = harness.calls.find((call) => call.command === "update_model_catalog");
  assert.ok(presentationSave, `${harness.editorError()} ${JSON.stringify(harness.calls)}`);
  assert.equal(presentationSave.args.updates[0].displayName, "Beta updated");
  assert.equal(harness.calls.some((call) => call.command === "save_model_settings"), false);
});

test("状态轮询不重建模型目录控件或覆盖未保存编辑", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  harness.toggleVisibility("alpha");
  harness.drag("alpha", "beta");
  const renders = harness.catalogRenders();

  await harness.tick();
  assert.equal(harness.catalogRenders(), renders);

  await harness.click("save-model-settings");
  const save = harness.calls.find((call) => call.command === "update_model_catalog");
  assert.deepEqual(save.args.updates.map(({ slug, visibility }) => ({ slug, visibility })), [
    { slug: "beta", visibility: "hide" },
    { slug: "alpha", visibility: "hide" },
  ]);

  assert.equal(harness.calls.some((call) => call.command === "update_model_policy"), false);
});

test("自动同步到达时保留模型列表草稿，撤销后应用最新目录", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  harness.toggleVisibility("alpha");
  harness.setCatalogModels([
    { slug: "alpha", displayName: "Alpha", description: "a", visibility: "list", priority: 1, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
    { slug: "beta", displayName: "Beta", description: "b", visibility: "hide", priority: 2 },
    { slug: "gamma", displayName: "Gamma", description: "g", visibility: "list", priority: 3, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
  ]);

  await harness.tick();
  assert.doesNotMatch(harness.catalogMarkup(), /data-model-slug="gamma"/);
  await harness.click("undo-model-settings");
  assert.match(harness.catalogMarkup(), /data-model-slug="gamma"/);
});

test("自动同步到达时不覆盖打开中的模型编辑草稿", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  harness.editModel("alpha");
  harness.inputEditor("displayName", "Alpha draft");
  harness.setCatalogModels([
    { slug: "alpha", displayName: "Alpha from Codex", description: "root", visibility: "list", priority: 1, contextWindow: 200000, maxContextWindow: 500000, supportedReasoningLevels: [{ effort: "low", description: "" }], defaultReasoningLevel: "low" },
    { slug: "beta", displayName: "Beta", description: "b", visibility: "hide", priority: 2 },
  ]);

  await harness.tick();
  assert.equal(harness.editorField("displayName").value, "Alpha draft");
});

test("目录状态变化重建列表后保留用户滚动位置", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  harness.setScrollTop(120);
  harness.setCatalogModels([
    { slug: "alpha", displayName: "Alpha", description: "a", visibility: "list", priority: 1 },
    { slug: "beta", displayName: "Beta", description: "updated", visibility: "hide", priority: 2 },
    { slug: "gamma", displayName: "Gamma", description: "new", visibility: "list", priority: 3 },
  ]);

  await harness.tick();

  assert.equal(harness.scrollTop(), 120);
  assert.match(harness.list.innerHTML, /data-model-slug="gamma"/);
});

test("拖拽源卡片内凹、目标高亮并在松手后替换模型目录位置", async () => {
  const harness = await catalogHarness();
  const result = harness.liveDrag("alpha", "beta");
  assert.deepEqual(result.during, ["alpha", "beta"]);
  assert.equal(result.targetHighlighted, true);
  assert.deepEqual(result.after, ["beta", "alpha"]);
  assert.deepEqual(harness.order(), ["beta", "alpha"]);

  const pointerHarness = await catalogHarness();
  const pointerResult = pointerHarness.pointerDrag("alpha", "beta");
  assert.deepEqual(pointerResult.during, ["alpha", "beta"]);
  assert.equal(pointerResult.targetHighlighted, true);
  assert.deepEqual(pointerResult.after, ["beta", "alpha"]);
});

test("模型按能力自动选路，旧 HTTP 偏好不会遮蔽新的 WS 能力", async () => {
  const harness = await catalogHarness();
  assert.match(harness.list.innerHTML, /WS 可用/);
  assert.match(harness.list.innerHTML, /压缩 HTTP/);
  assert.doesNotMatch(harness.list.innerHTML, /b-transport-toggle|data-model-transport|建议配置传输方式/);
  await harness.setCapabilities({ beta: { transport: "websocket", reasonCode: "ok" } });
  assert.match(harness.list.innerHTML, /data-model-slug="beta".*WS 可用/);
  assert.equal(harness.disabled("save-model-settings"), true);
  assert.equal(harness.restartVisible(), false);
  assert.equal(harness.restartRequired(), false);
});

test("model_not_allowed 使用面向用户的 AI Cove 提示", async () => {
  const harness = await catalogHarness({
    capabilityOverrides: { alpha: { allowed: false, reasonCode: "model_not_allowed" } },
  });

  assert.match(harness.list.innerHTML, /来自于 AI Cove 的提示：当前密钥或分组下此模型暂不可用/);
  assert.doesNotMatch(harness.list.innerHTML, /model_not_allowed/);
});

test("模型能力提示使用可移出滚动容器的单一浮层", async () => {
  const app = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const css = await readFile(new URL("../src/styles.css", import.meta.url), "utf8");
  const harness = await catalogHarness();

  assert.match(app, /b-model-capability/);
  assert.match(app, /c-transport__detail/);
  assert.doesNotMatch(harness.list.innerHTML, /class="state-indicator[^>]*title=/);
  assert.doesNotMatch(harness.list.innerHTML, /b-model-row__root-status[^>]*title=/);
  assert.match(css, /\.b-model-capability__tooltip\.c-transport__tooltip/);
  assert.match(css, /position: fixed/);
});

test("允许模型但尚未确认传输通道时统一升格为 HTTP", async () => {
  const harness = await catalogHarness({
    capabilityOverrides: { alpha: { transport: "http", reasonCode: "no_http_channel" } },
  });
  assert.match(harness.list.innerHTML, /压缩 HTTP/);
  assert.doesNotMatch(harness.list.innerHTML, /能力未知/);
  assert.doesNotMatch(harness.list.innerHTML, /不可用/);
});

test("模型缺失传输能力信息时统一升格为 HTTP", async () => {
  const harness = await catalogHarness({
    capabilityOverrides: { alpha: null },
  });
  assert.match(harness.list.innerHTML, /压缩 HTTP/);
  assert.doesNotMatch(harness.list.innerHTML, /能力未知/);
  assert.doesNotMatch(harness.list.innerHTML, /不可用/);
  assert.match(harness.list.innerHTML, /WebSocket 能力尚未确认，暂用 HTTP。Turbo 会尝试压缩/);
});

test("过期能力显示实际 HTTP 路由与待刷新状态", async () => {
  const harness = await catalogHarness({
    capabilityOverrides: { alpha: { allowed: true, transport: "http", reasonCode: "capability_expired" } },
  });
  assert.match(harness.list.innerHTML, /WebSocket 能力已过期，暂用 HTTP。Turbo 会尝试压缩/);
  assert.doesNotMatch(harness.list.innerHTML, /WS 可用/);
});

test("已确认不可用的候选不影响仅 HTTP 状态，且至少有一个候选可用", async () => {
  const confirmed = { allowed: true, transport: "http", reasonCode: "no_responses_websocket_channel" };
  const denied = { allowed: false, transport: "http", reasonCode: "model_not_allowed" };
  const websocket = { allowed: true, transport: "websocket", reasonCode: "ok" };
  const cases = [
    ["仅 HTTP", confirmed, confirmed, true],
    ["WS 暂不可用", confirmed, { allowed: true, transport: "http", reasonCode: "responses_websocket_unavailable" }, true],
    ["部分模型不可用", confirmed, denied, true],
    ["全部模型不可用", denied, denied, false],
    ["没有 HTTP 渠道", confirmed, { allowed: true, transport: "http", reasonCode: "no_http_channel" }, false],
    ["能力过期", confirmed, { allowed: true, transport: "http", reasonCode: "capability_expired" }, false],
    ["缺少能力", confirmed, null, false],
    ["支持 WS", confirmed, websocket, false],
    ["支持 WS 与不可用并存", websocket, denied, false],
  ];
  for (const [name, alpha, beta, httpOnly] of cases) {
    const harness = await catalogHarness({ capabilityOverrides: { alpha, beta } });
    assert.equal(harness.httpOnlyBadge.hidden, !httpOnly, name);
    assert.equal(harness.websocketVerification.hidden, httpOnly, name);
    assert.equal(harness.activationSummary.textContent === "HTTP 已生效", httpOnly, name);
  }
});

test("能力变化事件不等待轮询tick即更新现有候选徽标", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  assert.match(harness.list.innerHTML, /WS 可用/);
  await harness.emitCapabilities({ alpha: { allowed: true, transport: "http", reasonCode: "responses_websocket_unavailable" } });
  assert.doesNotMatch(harness.list.innerHTML, /WS 可用/);
  assert.match(harness.list.innerHTML, /model-capability-tooltip-alpha">压缩 HTTP/);
  assert.equal(harness.calls.filter((call) => call.command === "get_app_status").length, 1);
  assert.deepEqual(harness.intervalDelays(), [5000]);
  await harness.emitCapabilities({ alpha: { allowed: true, transport: "websocket", reasonCode: "ok" } });
  assert.match(harness.list.innerHTML, /WS 可用/);
});

test("能力变化事件在旧状态请求中合并且不被旧响应覆盖", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  const release = await harness.holdStatusRefresh();
  await harness.emitCapabilities({ alpha: { allowed: true, transport: "http", reasonCode: "responses_websocket_unavailable" } }, 32);
  await release();
  assert.doesNotMatch(harness.list.innerHTML, /WS 可用/);
  assert.equal(harness.calls.filter((call) => call.command === "get_app_status").length, 2);
  assert.deepEqual(harness.intervalDelays(), [5000]);
});

test("能力监听延迟注册在pagehide后仍清理且不再请求", async () => {
  const harness = await catalogHarness({ freshStatus: true, deferCapabilityListen: true });
  harness.pagehide();
  await harness.resolveCapabilityListen();
  assert.equal(harness.unlistenCalls(), 1);
  await harness.emitCapabilities({});
  assert.equal(harness.calls.filter((call) => call.command === "get_app_status").length, 0);
});

test("能力监听失败沿用已有轮询且隐藏事件在恢复可见后更新", async () => {
  const failed = await catalogHarness({ freshStatus: true, failCapabilityListen: true });
  await failed.setCapabilities({});
  assert.doesNotMatch(failed.list.innerHTML, /WS 可用/);
  assert.deepEqual(failed.intervalDelays(), [5000]);
  const hidden = await catalogHarness({ freshStatus: true });
  hidden.setHidden(true);
  await hidden.emitCapabilities({});
  assert.match(hidden.list.innerHTML, /WS 可用/);
  assert.equal(hidden.calls.filter((call) => call.command === "get_app_status").length, 0);
  hidden.setHidden(false);
  await new Promise((resolve) => setImmediate(resolve));
  assert.doesNotMatch(hidden.list.innerHTML, /WS 可用/);
  hidden.pagehide();
  assert.equal(hidden.unlistenCalls(), 1);
});

test("完整能力快照移除模型后不再保留旧 WS 标签", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  assert.match(harness.list.innerHTML, /WS 可用/);
  await harness.setCapabilities({});
  assert.doesNotMatch(harness.list.innerHTML, /WS 可用/);
  assert.match(harness.list.innerHTML, /能力尚未确认，暂用 HTTP/);
});

test("发现弹窗打开后目录发生冲突，已勾选的模型也不能导入", async () => {
  const harness = await catalogHarness({ initialConfigView: "catalog", discoveredModels: [{ slug: "gamma" }] });
  await harness.click("discover-models");
  harness.selectDiscovered("gamma");
  assert.equal(harness.disabled("import-all-models"), false);
  harness.setCatalogConflict();
  await harness.tick();
  assert.match(harness.discoverySummary().textContent, /只读/);
  assert.equal(harness.disabled("import-all-models"), true);
  assert.doesNotMatch(harness.discoveryList().innerHTML, /data-model-choice|data-model-import|b-model-discovery__check/);
});

test("目录冲突时可搜索上游模型，禁止单个和批量导入", async () => {
  const harness = await catalogHarness({
    initialConfigView: "catalog", catalogState: "conflict",
    catalogProblem: { canRepair: false, message: "目录冲突" },
    discoveredModels: [{ slug: "alpha" }, { slug: "gamma" }],
  });
  assert.equal(harness.disabled("discover-models"), false);
  assert.equal(harness.disabled("create-model"), true);
  await harness.click("discover-models");
  assert.match(harness.discoverySummary().textContent, /只读/);
  assert.match(harness.discoveryList().innerHTML, /已在目录/);
  await harness.inputDiscoveryFilter("gam");
  assert.match(harness.discoveryList().innerHTML, /gamma/);
  assert.doesNotMatch(harness.discoveryList().innerHTML, /alpha|data-model-choice|data-model-import/);
  await harness.importDiscovered("gamma");
  harness.selectDiscovered("gamma");
  await harness.click("import-all-models");
  assert.equal(harness.disabled("import-all-models"), true);
  assert.ok(!harness.calls.some(({ command }) => command === "save_model_settings"));
});

test("上游发现失败不应把模型目录标记为保存错误", async () => {
  const harness = await catalogHarness({ failDiscovery: true, initialConfigView: "catalog" });
  await harness.click("discover-models");
  assert.equal(harness.catalogState(), "owned");
  assert.doesNotMatch(harness.message.textContent, /模型候选目录未能保存/);
  assert.match(harness.discoverySummary().textContent, /模型发现未完成/);
  assert.match(harness.discoveryList().innerHTML, /discovery failed.*重新发现/);
});

test("空目录的修复按钮恢复候选，并提示重启 Codex", async () => {
  const harness = await catalogHarness({
    initialConfigView: "catalog",
    catalogProblem: { canRepair: true, message: "本地目录无法使用", detail: "invalid catalog" },
    models: [],
    discoveredModels: [{ slug: "restored-model", displayName: "Restored model", visibility: "list", priority: 1 }],
  });
  assert.equal(harness.disabled("discover-models"), true);
  assert.equal(harness.visible("repair-model-catalog"), true);
  assert.equal(harness.disabled("repair-model-catalog"), false);

  const releaseOldStatus = await harness.holdStatusRefresh();
  await harness.click("repair-model-catalog");
  await releaseOldStatus();

  assert.deepEqual(harness.order(), ["restored-model"]);
  assert.equal(harness.visible("repair-model-catalog"), false);
  assert.equal(harness.restartVisible(), true);
});

test("模型上下文待确认时不再显示额外提示", async () => {
  const harness = await catalogHarness();
  assert.equal(harness.message.textContent, "");
});

test("模型上下文来源待确认时不展示冗余来源标签", async () => {
  const harness = await catalogHarness({
    models: [
      { slug: "alpha", displayName: "Alpha", description: "a", visibility: "list", priority: 1, contextWindow: 200000, maxContextWindow: 500000, fieldSources: { contextWindow: "待确认", maxContextWindow: "待确认" } },
      { slug: "beta", displayName: "Beta", description: "b", visibility: "hide", priority: 2, contextWindow: 200000, maxContextWindow: 500000, fieldSources: { contextWindow: "用户", maxContextWindow: "用户" } },
    ],
  });
  assert.doesNotMatch(harness.catalogMarkup(), /data-model-source="待确认"/);
  assert.match(harness.catalogMarkup(), /data-model-source="用户">用户/);
});

test("新建模型只填 ID 即可保存，重复 ID 在弹窗中拦截", async () => {
  const harness = await catalogHarness();
  await harness.click("create-model");
  harness.inputEditor("slug", "alpha");
  await harness.saveEditor();
  assert.match(harness.editorError(), /ID 已存在/);
  assert.equal(harness.editorField("slug").getAttribute("aria-invalid"), "true");
  assert.equal(harness.calls.some((call) => call.command === "save_model_settings"), false);
  harness.inputEditor("slug", "gamma");
  await harness.saveEditor();
  const saved = harness.calls.find((call) => call.command === "save_model_settings");
  assert.equal(saved.args.models.find(({ slug }) => slug === "gamma").displayName, "gamma");
  assert.deepEqual(JSON.parse(JSON.stringify(saved.args.policy)), { defaultTransport: "auto", models: {} });
  assert.match(harness.list.innerHTML, /data-model-slug="gamma"/);
});

test("新建模型默认模板可直接通过完整性校验", async () => {
  const harness = await catalogHarness();
  await harness.click("create-model");
  harness.editorField("slug").value = "gamma";
  harness.editorField("displayName").value = "Gamma";
  await harness.saveEditor();

  const save = harness.calls.find((call) => call.command === "save_model_settings");
  assert.ok(save, harness.editorError());
  const model = save.args.models.find((candidate) => candidate.slug === "gamma");
  assert.equal(model.contextWindow, 275000);
  assert.equal(model.maxContextWindow, 275000);
  assert.equal(JSON.stringify(model.supportedReasoningLevels), JSON.stringify([
    { effort: "low", description: "" },
    { effort: "medium", description: "" },
    { effort: "high", description: "" },
    { effort: "xhigh", description: "" },
  ]));
  assert.equal(model.defaultReasoningLevel, "high");
  assert.equal(JSON.stringify(model.inputModalities), JSON.stringify(["text", "image"]));
  assert.equal(harness.editorField("reasoning-effort").value, "high");
  assert.doesNotMatch(harness.editorError(), /待确认/);
  assert.equal(harness.editorSource("contextWindow").textContent, "来源：模板");
  assert.equal(harness.editorSource("supportedReasoningLevels").textContent, "来源：模板");
});

test("选择 Codex 未声明的压缩阈值后，调整窗口不会重新生成阈值", async () => {
  const harness = await catalogHarness({ models: [{ slug: "alpha", displayName: "Alpha", description: "Alpha", visibility: "list", priority: 1,
    contextWindow: 1_000_000, maxContextWindow: 1_000_000, supportedReasoningLevels: [{effort:"high",description:""}], defaultReasoningLevel:"high", fieldSources: {autoCompactTokenLimit:"Codex 默认"} }] });
  harness.editModel("alpha"); harness.inputEditor("context-window",900000); await harness.saveEditor();
  const model=harness.calls.find(call=>call.command === "save_model_settings").args.models[0];
  assert.equal(model.contextWindow,900000);assert.equal(model.autoCompactTokenLimit,null);
});

test("修改上下文时保留 Codex 已声明的压缩阈值", async () => {
  const harness = await catalogHarness({ rootAvailable: true, rootFieldDigests: { alpha: { auto_compact_token_limit: "digest" } },
    models: [{ slug: "alpha", displayName: "Alpha", description: "Alpha", visibility: "list", priority: 1,
      contextWindow: 1_000_000, maxContextWindow: 1_000_000, autoCompactTokenLimit: 150_000,
      supportedReasoningLevels: [{ effort: "high", description: "" }], defaultReasoningLevel: "high" }] });
  harness.editModel("alpha");
  harness.inputEditor("context-window", 900_000);
  await harness.saveEditor();
  const saved = harness.calls.find(call => call.command === "save_model_settings");
  assert.equal(saved.args.models[0].autoCompactTokenLimit, 150_000);
});

test("异常模型上下文窗口在编辑器中应先钳制到最大值并可保存", async () => {
  const harness = await catalogHarness({
    models: [{
      slug: "ox-alpha",
      displayName: "ox-alpha",
      description: "异常上下文模型",
      visibility: "list",
      priority: 1,
      contextWindow: 1_000_000,
      maxContextWindow: 950_000,
      autoCompactTokenLimit: 900_000,
      supportedReasoningLevels: [{ effort: "low", description: "" }, { effort: "medium", description: "" }],
      defaultReasoningLevel: "medium",
    }],
  });

  harness.editModel("ox-alpha");
  assert.equal(harness.editorField("context-window").value, "950000");
  await harness.saveEditor();
  const save = harness.calls.find((call) => call.command === "save_model_settings");
  assert.ok(save, harness.editorError());
  const model = save.args.models.find((candidate) => candidate.slug === "ox-alpha");
  assert.equal(model.contextWindow, 950000);
  assert.equal(model.maxContextWindow, 950000);
  assert.equal(model.autoCompactTokenLimit, 855000);
});

test("编辑导入模型时可切换 minimal 并保留自定义强度和默认值", async () => {
  const custom = { effort: "custom", description: "上游专用档位" };
  const harness = await catalogHarness({ models: [{
    slug: "pi-model", displayName: "Pi", visibility: "list", contextWindow: 128000, maxContextWindow: 128000,
    supportedReasoningLevels: [{ effort: "minimal", description: "" }, custom], defaultReasoningLevel: "custom",
  }] });
  for (const checked of [false, true]) {
    harness.editModel("pi-model");
    const minimal = harness.effortOption("minimal");
    assert.equal(minimal.checked, !checked);
    minimal.checked = checked;
    await harness.saveEditor();
    const model = harness.calls.filter((call) => call.command === "save_model_settings").at(-1)?.args.models[0];
    assert.ok(model, harness.editorError());
    assert.equal(model.defaultReasoningLevel, "custom");
    assert.deepEqual(Array.from(model.supportedReasoningLevels, (level) => ({ ...level })),
      checked ? [{ effort: "minimal", description: "" }, custom] : [custom]);
  }
});

test("模型保存成功后再次编辑仍可提交新的修改", async () => {
  const harness = await catalogHarness();
  harness.editModel("alpha");
  harness.editorField("displayName").value = "Alpha first";
  await harness.saveEditor();
  harness.editModel("alpha");
  assert.equal(harness.editorField("displayName").value, "Alpha first");
  harness.editorField("displayName").value = "Alpha second";
  await harness.saveEditor();
  const saves = harness.calls.filter((call) => call.command === "save_model_settings");
  assert.equal(saves.length, 2);
  assert.equal(saves[1].args.models.find((model) => model.slug === "alpha").displayName, "Alpha second");
});

test("模型保存后状态轮询再编辑仍使用最新目录 revision", async () => {
  const harness = await catalogHarness({ freshStatus: true });
  harness.editModel("alpha");
  harness.editorField("displayName").value = "Alpha first";
  await harness.saveEditor();
  await harness.tick();
  harness.editModel("alpha");
  harness.editorField("displayName").value = "Alpha second";
  await harness.saveEditor();
  const saves = harness.calls.filter((call) => call.command === "save_model_settings");
  assert.equal(saves.length, 2);
  assert.equal(harness.editorError(), "");
});

test("模型首次保存后再次打开编辑器应恢复保存按钮", async () => {
  const harness = await catalogHarness();
  harness.editModel("alpha");
  harness.editorField("displayName").value = "Alpha first";
  await harness.saveEditor();
  harness.editModel("alpha");
  assert.equal(harness.editorActionDisabled("save"), false);
  assert.equal(harness.editorActionDisabled("undo"), false);
});

test("模型保存失败后仍可继续修正并重试", async () => {
  const harness = await catalogHarness({ failSave: true });
  harness.editModel("alpha");
  harness.editorField("displayName").value = "Alpha retry";
  await harness.saveEditor();
  assert.equal(harness.editorActionDisabled("save"), false);
  assert.equal(harness.editorActionDisabled("undo"), false);
});

test("全局覆盖提示只计入受影响的模型，改为按模型管理保留编辑和列表草稿", async () => {
  const h = await catalogHarness({ context: { mode: "ask", globalWindow: 600000 } });
  assert.equal(h.notice.hidden, false);
  assert.match(h.summary.textContent, /600k.*影响 1 个模型/);
  h.toggleVisibility("alpha");
  await h.click("keep-global-window");
  assert.equal(h.notice.hidden, true);
  assert.equal(h.restartVisible(), false);
  h.editModel();
  assert.match(h.editorField("window").textContent, /全局 600k.*上限 500k.*475k/);
  h.inputEditor("context-window", 872000);
  assert.match(h.editorField("window").textContent, /570k/);
  await h.click("use-model-windows");
  assert.equal(h.editorField("context-window").value, "872000");
  assert.match(h.editorField("window").textContent, /828.4k.*5%/);
  assert.equal(h.editorField("per-model").hidden, true);
  assert.equal(h.restartVisible(), true);
  assert.equal(h.disabled("save-model-settings"), false);
  assert.deepEqual(h.calls.filter(c => c.command === "choose_context_window").map(c => [c.args.expectedWindow, c.args.perModel]), [[600000, false], [600000, true]]);
  assert.ok(!h.calls.some(c => c.command === "save_model_settings"));
});

test("外部改写即时更新窗口和全局压缩提示，使用模型自己的预留比例", async () => {
  const h = await catalogHarness({ freshStatus: true, models: [{ slug: "alpha", displayName: "Alpha", priority: 1, visibility: "list", contextWindow: 272000, maxContextWindow: 872000, effectiveContextWindowPercent: 90 }] });
  assert.equal(h.notice.hidden, true);
  h.editModel();
  assert.match(h.editorField("window").textContent, /244.8k.*10%/);
  h.setContext({ mode: "external", globalWindow: 400000, compactLimit: 180000 });
  await h.tick();
  assert.match(h.summary.textContent, /外部.*400k/);
  assert.match(h.detail.textContent, /180k/);
  assert.match(h.editorField("window").textContent, /360k/);
  assert.match(h.editorField("compact-hint").textContent, /全局.*180,000/);
  await h.click("use-model-windows");
  assert.equal(h.choices.hidden, true);
  assert.match(h.summary.textContent, /全局自动压缩阈值.*180k/);
  assert.match(h.editorField("window").textContent, /244.8k/);
});

test("过期的窗口选择失败后仍可根据新值重新选择", async () => {
  const h = await catalogHarness({ freshStatus: true, context: { mode: "ask", globalWindow: 600000 } });
  h.setContext({ mode: "external", globalWindow: 400000 });
  await h.click("use-model-windows");
  assert.match(h.message.textContent, /配置已变化/);
  assert.equal(h.disabled("use-model-windows"), false);
  await h.tick();
  assert.match(h.summary.textContent, /400k/);
  await h.click("use-model-windows");
  assert.equal(h.notice.hidden, true);
});

test("手动设置上下文窗口时同时保存窗口、最大值和推导的压缩阈值", async () => {
  const harness = await catalogHarness();
  harness.editModel("alpha");
  assert.equal(harness.editorField("context-window").value, "200000");
  harness.inputEditor("context-window", 400000);
  assert.match(harness.editorField("compact-hint").textContent, /360,000 tokens/);
  await harness.saveEditor();
  const model = harness.calls.find((call) => call.command === "save_model_settings").args.models.find((candidate) => candidate.slug === "alpha");
  assert.equal(model.contextWindow, 400000);
  assert.equal(model.maxContextWindow, 400000);
  assert.equal(model.autoCompactTokenLimit, 360000);
});

test("输入或预设超过 Codex 上限时先调整草稿并提示保存，改回合法值会清除提示", async () => {
  const harness = await catalogHarness({ codexContextLimits: { alpha: 872_000 } });
  harness.editModel("alpha");
  const field = harness.editorField("context-window");
  const help = harness.editorField("context-help");
  assert.equal(field.max, "872000");
  harness.inputEditor("context-window", 1_000_000);
  assert.equal(field.value, "872000");
  assert.match(help.textContent, /Codex.*872,000.*保存调整/);
  harness.inputEditor("context-window", 512_000);
  assert.equal(field.value, "512000");
  assert.doesNotMatch(help.textContent, /保存调整/);
  harness.clickContextPreset(2_000_000);
  assert.equal(field.value, "872000");
  assert.match(help.textContent, /保存调整/);
  assert.ok(!harness.calls.some((c) => c.command === "save_model_settings"));
  await harness.saveEditor();
  const model = harness.calls.find((c) => c.command === "save_model_settings").args.models.find((m) => m.slug === "alpha");
  assert.deepEqual([model.contextWindow, model.maxContextWindow, model.autoCompactTokenLimit], [872_000, 872_000, 784_800]);
});

test("打开已有超限模型只调整不合法的值，保存前不改目录", async () => {
  const harness = await catalogHarness({ codexContextLimits: { alpha: 350_000 } });
  harness.editModel("alpha");
  assert.equal(harness.editorField("context-window").value, "200000");
  assert.match(harness.editorField("context-help").textContent, /350,000.*保存调整/);
  harness.closeEditor();
  assert.ok(!harness.calls.some((c) => c.command === "save_model_settings"));
  harness.editModel("alpha");
  await harness.saveEditor();
  const saved = harness.calls.find((c) => c.command === "save_model_settings").args.models[0];
  assert.deepEqual([saved.contextWindow, saved.maxContextWindow], [200_000, 350_000]);
});

test("上下文预设同时更新两个字段，编辑其他字段时保留原来的值", async () => {
  const harness = await catalogHarness();
  harness.editModel("alpha");
  harness.editorField("displayName").value = "Alpha renamed";
  await harness.saveEditor();
  const first = harness.calls.find((call) => call.command === "save_model_settings").args.models[0];
  assert.equal(first.contextWindow, 200000);
  assert.equal(first.maxContextWindow, 500000);

  harness.editModel("alpha");
  harness.clickContextPreset(512000);
  assert.equal(harness.editorField("context-window").value, "512000");
  await harness.saveEditor();
  const second = harness.calls.filter((call) => call.command === "save_model_settings").at(-1).args.models[0];
  assert.equal(second.contextWindow, 512000);
  assert.equal(second.maxContextWindow, 512000);
});

test("上下文窗口留空或填入小数时不会保存", async () => {
  const harness = await catalogHarness();
  harness.editModel("alpha");
  for (const value of ["", 124999, 272000.5]) {
    harness.inputEditor("context-window", value);
    await harness.saveEditor();
    assert.equal(harness.calls.some((call) => call.command === "save_model_settings"), false);
    assert.match(harness.editorError(), /125,000.*整数/);
  }
});

test("策略文件读取失败时在模型候选区保留可执行提示", async () => {
  const harness = await catalogHarness({ policyReason: "invalid_json" });
  assert.match(harness.list.innerHTML, /WS 可用/);
  assert.match(harness.message.textContent, /传输策略读取失败/);
  assert.match(harness.message.textContent, /invalid_json/);
});

test("产品图标气泡支持轻触关闭并打开 AI Cove", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const trigger = element({ action: "toggle-ai-cove-bubble", aiCoveTrigger: "" });
  const bubble = element({ action: "open-ai-cove", aiCoveBubble: "" });
  const popover = element({ aiCovePopover: "" });
  bubble.hidden = true;
  trigger.focused = false;
  trigger.focus = () => { trigger.focused = true; };
  const target = (action) => ({
    closest(selector) {
      if (selector === "[data-action]") return action;
      if (selector === "[data-ai-cove-popover]") return popover;
      return null;
    },
  });
  let onClick;
  let onKeydown;
  const document = {
    hidden: false,
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) {
      if (type === "click") onClick = handler;
      if (type === "keydown") onKeydown = handler;
    },
    querySelector(selector) {
      if (selector === "[data-ai-cove-trigger]") return trigger;
      if (selector === "[data-ai-cove-bubble]") return bubble;
      return null;
    },
    querySelectorAll(selector) { return selector === "[data-action]" ? [trigger, bubble] : []; },
  };
  const opened = [];
  const window = {
    location: { href: "file:///turbo/src/index.html?tab=live" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: false }),
    addEventListener() {},
    setInterval() {},
    open(...args) { opened.push(args); },
  };

  await runApp(source, { document, window, URL, Intl, Error });
  onClick({ target: target(trigger) });
  assert.equal(bubble.hidden, false);
  assert.equal(trigger.attributes.get("aria-expanded"), "true");

  onKeydown({ key: "Escape" });
  assert.equal(bubble.hidden, true);
  assert.equal(trigger.attributes.get("aria-expanded"), "false");
  assert.equal(trigger.focused, true);

  onClick({ target: target(trigger) });
  onClick({ target: target(bubble) });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(opened, [["https://ai-cove.com", "_blank", "noopener,noreferrer"]]);
  assert.equal(bubble.hidden, true);
});

function textNode(value) {
  return {
    nodeType: 3,
    nodeName: "#text",
    nodeValue: value,
    parentNode: null,
    get nextSibling() {
      const siblings = this.parentNode?.childNodes ?? [];
      return siblings[siblings.indexOf(this) + 1] ?? null;
    },
    cloneNode() { return textNode(this.nodeValue); },
    remove() {
      const siblings = this.parentNode?.childNodes;
      if (!siblings) return;
      siblings.splice(siblings.indexOf(this), 1);
      this.parentNode = null;
    },
  };
}

function domNode(name, attributes = {}, children = []) {
  let classNames = new Set(String(attributes.class ?? "").split(/\s+/u).filter(Boolean));
  const listeners = new Map();
  const node = {
    nodeType: 1,
    nodeName: name.toUpperCase(),
    tagName: name.toUpperCase(),
    parentNode: null,
    childNodes: [],
    open: false,
    inert: false,
    _attributes: new Map(Object.entries(attributes)),
    classList: {
      add(...names) {
        names.forEach((className) => classNames.add(className));
        node._attributes.set("class", Array.from(classNames).join(" "));
      },
      remove(...names) {
        names.forEach((className) => classNames.delete(className));
        if (classNames.size) node._attributes.set("class", Array.from(classNames).join(" "));
        else node._attributes.delete("class");
      },
      contains(className) { return classNames.has(className); },
    },
    get attributes() {
      return Array.from(this._attributes, ([attributeName, value]) => ({ name: attributeName, value }));
    },
    get firstChild() { return this.childNodes[0] ?? null; },
    get nextSibling() {
      const siblings = this.parentNode?.childNodes ?? [];
      return siblings[siblings.indexOf(this) + 1] ?? null;
    },
    getAttribute(attributeName) { return this._attributes.get(attributeName) ?? null; },
    setAttribute(attributeName, value) {
      this._attributes.set(attributeName, String(value));
      if (attributeName === "class") classNames = new Set(String(value).split(/\s+/u).filter(Boolean));
    },
    removeAttribute(attributeName) {
      this._attributes.delete(attributeName);
      if (attributeName === "class") classNames.clear();
    },
    addEventListener(type, handler) {
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(handler);
    },
    removeEventListener(type, handler) { listeners.get(type)?.delete(handler); },
    insertBefore(child, reference) {
      child.remove?.();
      const index = reference ? this.childNodes.indexOf(reference) : -1;
      this.childNodes.splice(index < 0 ? this.childNodes.length : index, 0, child);
      child.parentNode = this;
      return child;
    },
    cloneNode(deep = false) {
      return domNode(name, Object.fromEntries(this._attributes), deep ? this.childNodes.map((child) => child.cloneNode(true)) : []);
    },
    remove() {
      const siblings = this.parentNode?.childNodes;
      if (!siblings) return;
      siblings.splice(siblings.indexOf(this), 1);
      this.parentNode = null;
    },
  };
  children.forEach((child) => node.insertBefore(child, null));
  return node;
}

async function liveTailHarness(overrides = {}) {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  let status = {
    serviceHealthy: true,
    configState: "managed",
    recentRequests: [
      { id: 1, timestampMs: 1_000, status: 200, path: "/v1/responses", rawBytes: 100, sentBytes: 60, transport: "HTTP", result: "success" },
    ],
    trafficWindows: [],
    ...overrides,
  };
  const requestStream = element();
  requestStream.innerHTML = "";
  requestStream.insertAdjacentHTML = (_position, value) => { requestStream.innerHTML += value; };
  const connectionSnapshot = overrides.connectionSnapshot;
  const tooltipById = new Map();
  let requestStreamMarkup = "";
  let requestRow;
  let requestTrigger;
  let requestTooltip;
  if (overrides.enableTooltipRefresh) {
    requestRow = { dataset: { requestId: "1" } };
    requestRow.appendChild = (child) => { child.parentElement = requestRow; };
    requestTooltip = {
      parentElement: requestRow,
      querySelector: (selector) => selector === ".c-detail-context" ? requestTooltip : null,
      classList: { add() {}, remove() {} },
      style: { setProperty() {} },
      getBoundingClientRect: () => ({ width: 240, height: 80 }),
      innerHTML: "",
    };
    requestRow.querySelector = () => requestTooltip.parentElement === requestRow ? requestTooltip : null;
    requestTrigger = {
      parentElement: requestRow,
      getAttribute: (name) => name === "aria-describedby" ? "request-detail-1" : null,
      setAttribute() {},
      removeAttribute() {},
      contains: () => false,
      getBoundingClientRect: () => ({ top: 120, right: 320, bottom: 140 }),
      closest: (selector) => {
        if (selector === "[data-request-id]") return requestRow;
        return selector === ".c-transport__detail" ? requestTrigger : null;
      },
    };
    tooltipById.set("request-detail-1", requestTooltip);
    Object.defineProperty(requestStream, "innerHTML", {
      get: () => requestStreamMarkup,
      set: (value) => {
        requestStreamMarkup = String(value);
        requestTooltip.innerHTML = requestStreamMarkup;
      },
    });
    requestStream.querySelectorAll = (selector) => selector === "[data-request-id]" ? [requestRow] : [];
  }
  let onScroll;
  const terminal = {
    scrollHeight: 300,
    scrollTop: 0,
    clientHeight: 100,
    addEventListener(type, handler) {
      if (type === "scroll") onScroll = handler;
    },
  };
  const follow = element({ action: "follow-live", liveFollow: "" });
  follow.hidden = true;
  follow.closest = (selector) => selector === "[data-action]" ? follow : null;
  const followLabel = element({ liveFollowLabel: "" });
  const selectors = new Map([
    ["[data-request-stream]", requestStream],
    [".c-terminal__window", terminal],
    ["[data-live-follow]", follow],
    ["[data-live-follow-label]", followLabel],
  ]);
  if (connectionSnapshot) selectors.set("[data-connection-panel]", element());
  const elementsById = new Map();
  const body = element();
  body.tagName = "BODY";
  body.appendChild = (child) => { child.parentElement = body; return child; };
  let onClick;
  let onFocusIn;
  let onPointerOver;
  let onTick;
  const document = {
    hidden: false,
    readyState: "complete",
    body,
    addEventListener(type, handler) {
      if (type === "click") onClick = handler;
      if (type === "focusin") onFocusIn = handler;
      if (type === "pointerover") onPointerOver = handler;
    },
    getElementById(id) { return tooltipById.get(id) ?? elementsById.get(id) ?? null; },
    querySelector(selector) { return selectors.get(selector) ?? null; },
    querySelectorAll() { return []; },
  };
  const window = {
    __TAURI__: { core: { invoke: async (command) => command === "get_codex_thread_info"
      ? (overrides.threadInfoPromise ?? status)
      : { ...status, connectionSnapshot } } },
    location: { href: "tauri://localhost/?tab=live" },
    innerWidth: 1_280,
    innerHeight: 720,
    history: { replaceState() {} },
    addEventListener() {},
    setInterval(handler) { onTick = handler; },
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));

  return {
    follow,
    followLabel,
    requestStream,
    terminal,
    positionNetworkTooltip({ eventType = "pointerover", targetType = "detail", tooltipBounds, triggerBounds, cellBounds, viewportWidth, viewportHeight = 720, includePortal = false }) {
      window.innerWidth = viewportWidth;
      window.innerHeight = viewportHeight;
      const properties = new Map();
      const tooltipId = "request-detail-test";
      const detailParent = { tagName: "SPAN", appendChild(child) { child.parentElement = detailParent; return child; } };
      const tooltipClasses = new Set();
      const tooltip = {
        getBoundingClientRect: () => tooltipBounds,
        style: { setProperty(name, value) { properties.set(name, value); } },
        parentElement: detailParent,
        classList: {
          add(name) { tooltipClasses.add(name); },
          remove(name) { tooltipClasses.delete(name); },
        },
      };
      elementsById.set(tooltipId, tooltip);
      const trigger = {
        parentElement: detailParent,
        closest(selector) {
          if (cellBounds && selector === ".c-transport") return { closest: () => ({ getBoundingClientRect: () => cellBounds }) };
          return selector === (targetType === "row" ? ".c-request-row" : ".c-transport__detail") ? trigger : null;
        },
        getAttribute: (name) => name === "aria-describedby" ? tooltipId : null,
        setAttribute() {},
        removeAttribute() {},
        contains: () => false,
        getBoundingClientRect: () => triggerBounds,
      };
      (eventType === "focusin" ? onFocusIn : onPointerOver)({ target: trigger });
      const placement = Object.fromEntries(properties);
      if (includePortal) {
        placement.parentTag = tooltip.parentElement?.tagName;
        placement.className = Array.from(tooltipClasses).join(" ");
      }
      return placement;
    },
    async click(action) {
      const control = action === "follow-live" ? follow : element({ action });
      control.closest = (selector) => selector === "[data-action]" ? control : null;
      onClick({ target: control });
      await new Promise((resolve) => setImmediate(resolve));
    },
    scrollTo(scrollTop) {
      terminal.scrollTop = scrollTop;
      onScroll();
    },
    setRequests(recentRequests) { status = { ...status, recentRequests }; },
    setSessionNames(sessionNames) { status = { ...status, sessionNames }; },
    hoverFirstDetail() { onPointerOver?.({ target: requestTrigger }); },
    tooltipHtml() { return requestTooltip?.innerHTML ?? ""; },
    tooltipParent() { return requestTooltip?.parentElement?.tagName ?? null; },
    tick: () => onTick(),
  };
}

async function liveRecoveryHarness(status, managedModels, managedAgentCount) {
  const states = ["service-title", "activation-summary", "config-state", "config-agents"].map(state => element({state}));
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const recovery = motionElement({}, true);
  const title = element();
  const message = element();
  const action = element({ action: "open-config" });
  const codex = element({ fallback: "" });
  const hint = element();
  const restart = element({ action: "restart-codex", managed: "true" });
  const httpOnly = element({ visible: "websocket-no-models" });
  const verify = element({ visible: "websocket-verification" });
  const strands = element();
  let agentsReady;
  const selectors = new Map([
    ["[data-codex-status]", codex],
    ["[data-codex-advice]", hint],
    ["[data-live-recovery]", recovery],
    ["[data-live-recovery-title]", title],
    ["[data-live-recovery-message]", message],
    ["[data-live-recovery-action]", action],
  ]);
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelector(selector) { return selectors.get(selector) ?? null; },
    querySelectorAll(selector) {
      if (selector === "[data-strands]") return [strands];
      if (selector === "[data-visible]") return [httpOnly, verify];
      return selector === "[data-state]" ? states : selector === "[data-action]" ? [restart] : [];
    },
  };
  const window = {
    TurboAgents: managedModels && { bind({ onAgentsReady }) {
      agentsReady = onAgentsReady;
      return { managedModels: () => managedModels, managedAgentCount, matchedOperation, activate() {}, observe() {} };
    } },
    __TAURI__: { core: { invoke: async () => status } },
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));
  return { action, message, recovery, title, states, codex, hint, restart, httpOnly, verify, strands, agentsReady };
}

test("已接管模型按实际端点判断 HTTP，仅已知可用的通道免于 WS 验证", async () => {
  const http = { allowed: true, http: true, transport: "http", reasonCode: "no_responses_websocket_channel" };
  const ws = { allowed: true, http: true, transport: "websocket", reasonCode: "ok" };
  const cases = [
    ["仅 HTTP", http, "openai_responses", true],
    ["允许 HTTP 但缺少通道", { ...http, http: false }, "openai_responses", false],
    ["已过期", { ...http, reasonCode: "capability_expired" }, "openai_chat", false],
    ["未知能力", undefined, "openai_chat", false],
    ["密钥不可用", { ...http, allowed: false }, "openai_chat", false],
    ["模型支持 WS，当前使用 Chat", ws, "openai_chat", true],
    ["模型支持 WS，当前使用 Responses", ws, "openai_responses", false],
  ];
  for (const [name, capability, apiFormat, onlyHttp] of cases) {
    const managed = [{ rawModelId: "pi-model", apiFormat }];
    const view = await liveRecoveryHarness({
      serviceHealthy: true, configState: "blocked", codexState: "unavailable", compressionVerified: true,
      websocketState: "failed", transportCapabilities: { "pi-model": capability, unused: ws },
    }, managed);
    assert.equal(view.httpOnly.hidden, !onlyHttp, name);
    assert.equal(view.verify.hidden, onlyHttp, name);
    assert.equal(view.states[1].textContent === "HTTP 已生效", onlyHttp, name);
    if (onlyHttp) assert.equal(view.recovery.hidden, true, name);
    managed.push({ rawModelId: "unused", apiFormat: "openai_responses" });
    view.agentsReady();
    assert.equal(view.httpOnly.hidden, true, name);
    assert.equal(view.verify.hidden, false, name);
  }
});

test("Pi 的 Responses 绑定禁用 WS，缺少快照时不阻止已确认的 Codex HTTP 状态", async () => {
  const managed = [
    { rawModelId: "codex-model", apiFormat: "openai_responses" },
    { rawModelId: "pi-model", apiFormat: "openai_responses", bindingVersion: "pi-v1", httpOnlyRoute: true },
  ];
  const view = await liveRecoveryHarness({
    serviceHealthy: true, configState: "managed", compressionVerified: true,
    websocketVerified: true, websocketZstdVerified: true,
    transportCapabilities: {
      "codex-model": { allowed: true, http: true, transport: "http", reasonCode: "no_responses_websocket_channel" },
    },
  }, managed);
  assert.equal(view.httpOnly.hidden, false);
  assert.equal(view.verify.hidden, true);
  assert.equal(view.states[1].textContent, "HTTP 已生效");
  assert.equal(view.strands.getAttribute("aria-label"), "3/3 项已验证");
});

test("仅 HTTP 绑定缺少快照时，只接受当前版本和模型的真实 HTTP 推理成功记录", async () => {
  const model = { rawModelId: "writer", apiFormat: "openai_responses", bindingVersion: "pi-v1", httpOnlyRoute: true };
  const origin = { agent: "pi", version: model.bindingVersion, apiFormat: model.apiFormat };
  const request = { id: 1, origin, model: "writer", path: "/v1/responses", transport: "HTTP", result: "success", status: 200 };
  for (const [name, event, capability, expected] of [
    ["已成功", request, undefined, true],
    ["回退后完成", { ...request, result: "fallback" }, undefined, true],
    ["未发送请求", null, undefined, false],
    ["未归属的同名请求", { ...request, origin: undefined }, undefined, false],
    ["旧版本", { ...request, origin: { ...origin, version: "pi-v0" } }, undefined, false],
    ["不同模型", { ...request, model: "other" }, undefined, false],
    ["不同端点", { ...request, origin: { ...origin, apiFormat: "openai_chat" } }, undefined, false],
    ["读取目录", { ...request, path: "/v1/models" }, undefined, false],
    ["非 HTTP", { ...request, transport: "WS" }, undefined, false],
    ["失败", { ...request, result: "error" }, undefined, false],
    ["结果未知", { ...request, status: 499 }, undefined, false],
    ["当前密钥不可用", request, { allowed: false, reasonCode: "model_not_allowed" }, false],
    ["无 HTTP 通道", request, { allowed: true, http: false, reasonCode: "no_http_channel" }, false],
  ]) {
    const view = await liveRecoveryHarness({
      serviceHealthy: true, configState: "managed", compressionVerified: true,
      recentRequests: event ? [event] : [], transportCapabilitiesByVersion: { "pi-v1": { writer: capability } },
    }, [model]);
    assert.equal(view.httpOnly.hidden, !expected, name);
    assert.equal(view.verify.hidden, expected, name);
  }
  const view = await liveRecoveryHarness({
    serviceHealthy: true, configState: "managed", compressionVerified: true, recentRequests: [request],
  }, [{ ...model, httpOnlyRoute: false }]);
  assert.equal(view.httpOnly.hidden, true, "普通 Responses 的 HTTP 流量不能证明 WS 不可用");
});

test("同名模型按接管版本隔离，缺少当前版本时不能借用其他密钥或启动时的能力", async () => {
  const http = { allowed: true, http: true, transport: "http", reasonCode: "no_responses_websocket_channel" };
  const websocket = { allowed: true, http: true, transport: "websocket", reasonCode: "ok" };
  const model = { rawModelId: "same", apiFormat: "openai_responses" };
  const managed = [{ ...model, bindingVersion: "pi-v1" }];
  const view = await liveRecoveryHarness({
    serviceHealthy: true, configState: "managed", compressionVerified: true,
    transportCapabilities: { same: http },
    transportCapabilitiesByVersion: { "pi-v1": { same: http }, "codex-v1": { same: websocket } },
  }, managed);
  assert.equal(view.httpOnly.hidden, false);
  for (const bindingVersion of ["codex-v1", "pi-v2"]) {
    managed.push({ ...model, bindingVersion });
    view.agentsReady();
    assert.equal(view.httpOnly.hidden, true, bindingVersion);
    assert.equal(view.verify.hidden, false, bindingVersion);
    managed.pop();
  }
});

test("部分能力缓存中，缺失的 Chat、Messages 和 Gemini 不影响已确认的 HTTP 端点", async () => {
  const http = { allowed: true, http: true, transport: "http", reasonCode: "no_responses_websocket_channel" };
  const managed = [
    { rawModelId: "confirmed", apiFormat: "openai_responses" },
    { rawModelId: "denied", apiFormat: "openai_responses" },
    ...Array.from({ length: 8 }, (_, i) => ({ rawModelId: "chat-" + i, apiFormat: "openai_chat" })),
    ...Array.from({ length: 3 }, (_, i) => ({ rawModelId: "messages-" + i, apiFormat: "anthropic" })),
    { rawModelId: "gemini", apiFormat: "gemini_native" },
  ];
  const view = await liveRecoveryHarness({
    serviceHealthy: true, configState: "managed", codexState: "waiting_start", compressionVerified: true,
    transportCapabilities: {
      confirmed: http, denied: { ...http, allowed: false, reasonCode: "model_not_allowed" },
      expired: { ...http, reasonCode: "capability_expired" },
    },
  }, managed);
  assert.equal(view.verify.hidden, true);
  assert.equal(view.states[1].textContent, "HTTP 已生效");
  for (const rawModelId of ["missing", "expired"]) {
    managed.push({ rawModelId, apiFormat: "openai_responses" });
    view.agentsReady();
    assert.equal(view.verify.hidden, false, rawModelId);
    managed.pop();
  }
  managed.shift();
  view.agentsReady();
  assert.equal(view.httpOnly.hidden, true);
});

test("启用中的模型优先于旧 Codex 目录，HTTP 链路只统计三项验证", async () => {
  const view = await liveRecoveryHarness({
    serviceHealthy: true, configState: "managed", codexState: "active", compressionVerified: true,
    catalog: { state: "owned", models: [{ slug: "legacy" }] },
    transportCapabilities: {
      active: { allowed: true, http: true, transport: "http", reasonCode: "responses_websocket_unavailable" },
      legacy: { allowed: true, http: true, transport: "websocket", reasonCode: "ok" },
    },
  }, [{ rawModelId: "active", apiFormat: "openai_responses" }]);
  assert.equal(view.httpOnly.hidden, false);
  assert.equal(view.strands.getAttribute("aria-label"), "3/3 项已验证");
});

test("未配置 Codex 时本地服务可独立运行", async () => {
  const { recovery, states } = await liveRecoveryHarness({
    serviceHealthy: true, configState: "blocked", codexState: "unavailable",
  });
  assert.equal(recovery.hidden, true);
  assert.deepEqual(states.map(el => el.textContent), ["本地通道可用", "请在智能体中查看各自的接入状态", "按智能体管理", "检查中"]);
});

test("Tauri 首帧在真实状态返回前保持未验证", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const states = [
    element({ state: "service-title" }),
    element({ state: "websocket-status" }),
    element({ state: "requests" }),
  ];
  const tabs = [element({ tab: "config" }), element({ tab: "runtime" })];
  const panels = [element({ panel: "config" }), element({ panel: "runtime" })];
  const invoked = [];
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelectorAll(selector) {
      if (selector === "[data-state]") return states;
      if (selector === "[data-tab]") return tabs;
      if (selector === "[data-panel]") return panels;
      return [];
    },
  };
  const window = {
    __TAURI__: { core: { invoke: (command) => { invoked.push(command); return new Promise(() => {}); } } },
    location: { href: "tauri://localhost/?tab=config" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, window, URL, Intl });

  assert.equal(states[0].textContent, "正在读取状态");
  assert.equal(states[1].textContent, "等待首次连接验证");
  assert.equal(states[2].textContent, "0");
  assert.deepEqual(invoked, ["get_app_status"]);
});

test("Codex 行按桌面状态显示启动、重启和验证，运行偏好不受影响", async () => {
  for (const [codexState, label, action] of [
    ["restart_required", "待重启", "重启"], ["waiting_start", "已接管", "启动"],
    ["restarting", "正在重启", "重启中…"], ["waiting_request", "等待请求", "重启"],
    ["active", "已生效", "重启"], ["assigned", "已配置 · 待验证", "重启"],
  ]) {
    const { codex, restart, recovery, states } = await liveRecoveryHarness({
      serviceHealthy: true, configState: "managed", codexState, websocketHandshakes: 1,
    });
    assert.equal(codex.textContent, label);
    if (codexState === "waiting_start") assert.equal(codex.classList.contains("warning"), false);
    assert.equal(restart.textContent, action);
    assert.equal(restart.disabled, codexState === "restarting");
    assert.equal(recovery.hidden, true);
    assert.doesNotMatch(states[1].textContent, /Codex|重启/);
  }
});

test("Codex 桌面会话的 401 不会被其他会话的成功请求掩盖", async () => {
  const now = Date.now();
  const failed = { agent: "codex", threadId: "desktop", path: "/v1/responses", timestampMs: now - 2000,
    route: "directHttp", result: "error", status: 401 };
  const success = { ...failed, timestampMs: now, result: "success", status: 200 };
  for (const [events, warning] of [
    [[failed], true],
    [[failed, { ...success, threadId: "t3" }], true],
    [[failed, { ...success, result: "error" }], true],
    [[failed, success], false],
    [[{ ...failed, agent: "pi" }], false],
    [[{ ...failed, path: "/v1/models" }], false],
    [[{ ...failed, timestampMs: now - 360_000 }], false],
  ]) {
    const view = await liveRecoveryHarness({ serviceHealthy: true, configState: "managed", codexState: "active",
      websocketEnabled: false, recentRequests: events });
    assert.equal(view.codex.textContent, warning ? "认证失败" : "已生效");
    assert.equal(view.codex.classList.contains("warning"), warning);
    assert.equal(view.hint.hidden, !warning);
    if (warning) assert.match(view.hint.textContent, /401.*密钥/);
    assert.equal(view.restart.dataset.required, "false");
  }
});

test("仅 Codex 自己持续回退时才在智能体行建议重启", async () => {
  const recentRequests = [60, 50, 40, 30, 20, 10].map((age) => ({
    timestampMs: Date.now() - age * 1000, path: "/v1/responses", route: "directHttp", result: "success",
  }));
  for (const agent of [undefined, "pi", "codex"]) {
    for (const restored of [false, true]) {
      const events = recentRequests.map((r) => ({ ...r, origin: { agent } }));
      if (restored) events[0].route = "hybridWs";
      const { hint, recovery, restart } = await liveRecoveryHarness({ serviceHealthy: true, configState: "managed",
        codexState: "active", websocketEnabled: true, recentRequests: events });
      assert.equal(recovery.hidden, true);
      assert.equal(hint.hidden, agent !== "codex");
      assert.equal(restart.dataset.required, String(agent === "codex"));
      if (agent === "codex") assert.match(hint.textContent, restored ? /部分旧任务/ : /近期请求/);
    }
  }
});

test("Codex 重启失败时只在智能体行显示失败原因和重试入口", async () => {
  const configMessage = "未找到 Codex Desktop 安装，请手动打开 Codex 后重试";
  const { hint, restart, recovery, codex } = await liveRecoveryHarness({
    serviceHealthy: true, configState: "managed", codexState: "restart_failed", restartRequired: true, configMessage,
  });
  assert.equal(recovery.hidden, true);
  assert.equal(codex.textContent, "重启失败");
  assert.equal(hint.textContent, configMessage);
  assert.equal(restart.getAttribute("aria-label"), "重试启动 Codex");
});

test("HTTP AI Cove 上游显示 HTTPS 修复提示而不是离线故障", async () => {
  // Given: 当前上游是 AI Cove 域名，但配置使用了 HTTP，服务尚未启动。
  const { action, message, recovery, title } = await liveRecoveryHarness({
    serviceHealthy: false,
    configState: "needs_https",
    configMessage: "当前上游 http://long-api.ai-cove.com 使用 HTTP，请改为 HTTPS 后重试接管",
    aiCoveUpstream: true,
    upstream: "http://long-api.ai-cove.com",
  });

  // When: Turbo 渲染配置前置条件失败状态。
  // Then: 用户看到可执行的 HTTPS 修复和重试动作，而不是“本地服务离线”。
  assert.equal(recovery.hidden, false);
  assert.equal(title.textContent, "上游需要 HTTPS");
  assert.match(message.textContent, /请改为 HTTPS/);
  assert.equal(action.dataset.action, "retry-takeover");
});

test("HTTP AI Cove 上游的聚合状态使用待调整而不是阻塞或离线", async () => {
  // Given: 后端明确报告需要 HTTPS，服务尚未启动。
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const service = element({ state: "service-runtime", status: "waiting" });
  const servicePrerequisite = element({ state: "service-prerequisite", status: "waiting" });
  const http = element({ state: "http-status", status: "waiting" });
  const stateNodes = [service, servicePrerequisite, http];
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelector() { return null; },
    querySelectorAll(selector) { return selector === "[data-state]" ? stateNodes : []; },
  };
  const window = {
    __TAURI__: { core: { invoke: async () => ({
      serviceHealthy: false,
      configState: "needs_https",
      configMessage: "当前上游使用 HTTP，请改为 HTTPS 后重试接管",
    }) } },
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval() {},
  };

  // When: Turbo 渲染状态聚合字段。
  await runApp(source, { document, Error, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));

  // Then: 所有相关聚合项都是待调整/等待配置，不显示阻塞或离线色。
  assert.equal(service.textContent, "需要调整");
  assert.equal(service.dataset.status, "required");
  assert.equal(servicePrerequisite.textContent, "待调整");
  assert.equal(servicePrerequisite.dataset.status, "required");
  assert.equal(http.textContent, "等待配置");
  assert.equal(http.dataset.status, "required");
});

test("最新 Responses 请求已恢复 WebSocket 时不再提示重启", async () => {
  // Given: 一段持续 HTTP 降级之后，最新请求已经通过 Hybrid WS 完成。
  const now = Date.now();
  const recentRequests = [50, 40, 30, 20, 10].map((ageSeconds, index) => ({
    id: index + 1,
    timestampMs: now - ageSeconds * 1_000,
    path: "/v1/responses",
    route: "directHttp",
  }));
  recentRequests.push({ id: 6, timestampMs: now - 5_000, path: "/v1/responses", route: "hybridWs" });

  // When: Turbo 渲染当前状态。
  const { recovery } = await liveRecoveryHarness({
    serviceHealthy: true,
    configState: "managed",
    codexState: "active",
    websocketEnabled: true,
    websocketState: "connected",
    recentRequests,
  });

  // Then: 已恢复的通道不再提示用户重复重启。
  assert.equal(recovery.hidden, true);
});

test("少量直连 HTTP 不提示重启 Codex", async () => {
  // Given: 配置正常，但最近只有四次 Responses 直连 HTTP。
  const now = Date.now();
  const recentRequests = [240, 180, 120, 60].map((ageSeconds, index) => ({
    id: index + 1,
    timestampMs: now - ageSeconds * 1_000,
    path: "/v1/responses",
    route: "directHttp",
  }));

  // When: Turbo 渲染当前状态。
  const { recovery } = await liveRecoveryHarness({
    serviceHealthy: true,
    configState: "managed",
    codexState: "active",
    websocketEnabled: true,
    websocketState: "connected",
    recentRequests,
  });

  // Then: 冷启动或零散 HTTP 不产生恢复提示。
  assert.equal(recovery.hidden, true);
});

test("WebSocket 已关闭时不把直连 HTTP 误判为降级", async () => {
  // Given: 用户主动关闭 WebSocket，最近请求自然全部使用 HTTP。
  const now = Date.now();
  const recentRequests = [60, 50, 40, 30, 20, 10].map((ageSeconds, index) => ({
    id: index + 1,
    timestampMs: now - ageSeconds * 1_000,
    path: "/v1/responses",
    route: "directHttp",
  }));

  // When: Turbo 渲染当前状态。
  const { recovery } = await liveRecoveryHarness({
    serviceHealthy: true,
    configState: "managed",
    codexState: "active",
    websocketEnabled: false,
    recentRequests,
  });

  // Then: 不提示重启 Codex。
  assert.equal(recovery.hidden, true);
});

test("HTTP 502 记录显示协议、网络异常和可访问排查提示", async () => {
  const now = Date.now();
  const networkError = (id, ageSeconds) => ({
    id,
    timestampMs: now - ageSeconds * 1_000,
    status: 502,
    path: "/v1/responses",
    route: "directHttp",
    rawBytes: 675_100,
    sentBytes: 227_400,
    transport: "HTTP",
    result: "error",
    failureStage: "connect",
  });
  const networkErrors = [60, 50, 40, 30, 20, 10].map((ageSeconds, index) => networkError(index + 1, ageSeconds));

  const { recovery } = await liveRecoveryHarness({
    serviceHealthy: true,
    configState: "managed",
    codexState: "active",
    websocketEnabled: true,
    websocketState: "connected",
    recentRequests: networkErrors,
  });

  assert.equal(recovery.hidden, true);

  const { requestStream } = await liveTailHarness({ recentRequests: [networkErrors.at(-1)] });
  assert.match(requestStream.innerHTML, /压缩 HTTP/);
  assert.match(requestStream.innerHTML, /网络异常/);
  assert.match(requestStream.innerHTML, /aria-describedby="request-detail-6"/);
  assert.match(requestStream.innerHTML, /id="request-detail-6" role="tooltip"><strong>请求详情<\/strong>/);
  assert.match(requestStream.innerHTML, /<dt>模型<\/dt><dd>—<\/dd>/);
  assert.match(requestStream.innerHTML, /<dt>异常<\/dt><dd>TCP 连接失败。Turbo 在本机记录了 502。<br>可切换网络排查。如果问题持续，请联系管理员。<\/dd>/);
  assert.doesNotMatch(requestStream.innerHTML, /压缩 HTTP · 失败/);
});

test("自动压缩 HTTP 在传输中断时区分本机 502 和上游返回的 502", async () => {
  const base = {
    status: 502, result: "error", path: "/v1/responses", transport: "HTTP",
    route: "hybridCapabilityHttp", compressed: true, rawBytes: 634010, sentBytes: 177951,
  };
  const cases = [
    { failureStage: "write", failureReason: "upstream request failed (stage=write)" },
    { failureStage: "reset", failureReason: "上游请求失败（502）" },
    { failureStage: "upstreamHttp", route: "directHttp", failureReason: "HTTP upstream returned status 502 Bad Gateway" },
    { failureStage: "upstreamHttp", failureReason: "上游请求失败（502）" },
    { failureReason: "upstream request failed (stage=write)" },
    { failureReason: "HTTP upstream returned status 502 Bad Gateway" },
    { route: "directHttp", compressed: undefined },
    { transport: undefined, compressed: undefined, failureReason: "HTTP stream ended before terminal response event" },
  ];
  const { requestStream } = await liveTailHarness({
    recentRequests: cases.map((item, index) => ({ ...base, ...item, id: index + 1, timestampMs: 1000 + index })),
  });
  const rows = requestStream.innerHTML.match(/<tr\b.*?<\/tr>/g) ?? [];
  assert.equal(rows.length, cases.length);
  for (const index of [0, 1, 4]) {
    assert.match(rows[index], /压缩 HTTP · 网络异常.*自动 → 压缩 HTTP.*请求体已压缩。.*Turbo 在本机记录了 502。/);
    assert.doesNotMatch(rows[index], /上游返回状态码|上游原因|本地压缩失败|未发送|stage=/);
  }
  assert.match(rows[0], /发送请求或等待响应时出错/);
  assert.match(rows[1], /连接重置或提前关闭/);
  for (const index of [2, 3, 5]) {
    assert.match(rows[index], /上游返回状态码 502/);
    assert.doesNotMatch(rows[index], /网络异常|在本机记录/);
  }
  assert.match(rows[6], /无法确认 502 的来源/);
  assert.doesNotMatch(rows[6], /网络异常|上游返回状态码/);
  assert.match(rows[7], /网络异常.*读取响应时出错/);
  assert.doesNotMatch(rows[7], /上游返回状态码|请求体已压缩/);
});

test("首批 HTTP 状态在请求列表中显示可执行的通用提示", async () => {
  const statuses = [
    [401, "认证失败", "hybridColdStartHttp", "首轮 HTTP"],
    [403, "认证失败", "directHttp", "压缩 HTTP"],
    [404, "地址不存在", "directHttp", "压缩 HTTP"],
    [408, "请求超时", "directHttp", "压缩 HTTP"],
    [413, "内容过大", "directHttp", "压缩 HTTP"],
    [429, "请求过于频繁", "directHttp", "压缩 HTTP"],
    [500, "服务不可用", "directHttp", "压缩 HTTP"],
    [503, "服务不可用", "directHttp", "压缩 HTTP"],
    [504, "请求超时", "directHttp", "压缩 HTTP"],
  ];
  const { requestStream } = await liveTailHarness({
    recentRequests: statuses.map(([status, , route], index) => ({
      id: index + 1,
      timestampMs: 1_000 + index,
      status,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "HTTP",
      route,
      result: "error",
    })),
  });

  const rows = requestStream.innerHTML.match(/<tr\b.*?<\/tr>/g) ?? [];
  statuses.forEach(([, label, , transport], index) => {
    assert.match(rows[index] ?? "", new RegExp(`${transport}.*${label}`));
    assert.match(rows[index] ?? "", /<dt>异常<\/dt><dd>上游返回状态码/);
  });
});

test("认证失败列表只显示短标签，hover 保留上游原因且不归因本地密钥", async () => {
  const { requestStream } = await liveTailHarness({
    recentRequests: [{
      id: 401,
      timestampMs: 1_000,
      status: 401,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "WS",
      route: "hybridWs",
      result: "error",
      model: "gpt-5.3-codex",
      sessionId: "会话 01",
      connectionId: "连接 02",
      sessionName: "代码审查",
      failureReason: "token_invalidated: Your authentication token has been invalidated. Please try signing in again.",
    }],
  });
  assert.match(requestStream.innerHTML, /Hybrid WS.*认证失败/);
  assert.match(requestStream.innerHTML, /<dt>模型<\/dt><dd>gpt-5\.3-codex<\/dd>/);
  assert.match(requestStream.innerHTML, /<dt>会话\/连接<\/dt><dd>— · —<\/dd>/);
  assert.match(requestStream.innerHTML, /<dt>会话名称<\/dt><dd>代码审查<\/dd>/);
  assert.match(requestStream.innerHTML, /<dt>异常<\/dt><dd>上游返回状态码 401。<br>上游原因：token_invalidated: Your authentication token has been invalidated\. Please try signing in again\.<\/dd>/);
  assert.doesNotMatch(requestStream.innerHTML, /检查 API 密钥/);
});

test("已绑定请求区分旧版 499、客户端取消和上游响应，压缩以实际传输为准", async () => {
  const base = { timestampMs: 1000, result: "error", path: "/v1/chat/completions", transport: "HTTP",
    route: "directHttp", status: 499, origin: { agent: "pi" }, rawBytes: 12000, bodyBytes: 9000, sentBytes: 1500 };
  const { requestStream } = await liveTailHarness({ recentRequests: [
    { ...base, id: 1, failureReason: "上游请求失败（499）" },
    { ...base, id: 2, compressed: true, failureStage: "clientClosed" },
    { ...base, id: 3, compressed: false, failureStage: "upstreamHttp" },
    { ...base, id: 4, status: 200, result: "success", sentBytes: 9000, imageCompression: { count: 1 } },
    { ...base, id: 5, status: 200, result: "success", route: "hybridCapabilityHttp", compressed: false },
  ] });
  const rows = requestStream.innerHTML.split('<tr class="c-request-row').slice(1);
  assert.equal(rows.length, 5);
  assert.match(rows[0], /压缩 HTTP · 结果未确认.*旧版 Turbo/);
  assert.doesNotMatch(rows[0], /请求已取消|上游返回状态码/);
  assert.match(rows[1], /压缩 HTTP · 请求已取消.*客户端在响应完成前/);
  assert.match(rows[2], />HTTP · 请求已取消.*上游返回状态码 499/);
  assert.match(rows[3], />HTTP<\/span>/);
  assert.match(rows[4], /自动 → HTTP/);
});

test("本机接收中断、读取失败及旧版误报的 413 都与上游 413 分开显示", async () => {
  const base = { timestampMs: 1000, result: "error", path: "/v1/responses", transport: "HTTP",
    route: "directHttp", rawBytes: 2, sentBytes: 0, failureStage: "localRequestBody" };
  const { requestStream } = await liveTailHarness({ recentRequests: [
    { ...base, id: 1, status: 499, failureReason: "客户端在请求发送完成前断开了连接。" },
    { ...base, id: 2, status: 400, failureReason: "Turbo 未能完整读取本地请求。" },
    { ...base, id: 3, status: 413, rawBytes: 0, failureStage: undefined, failureReason: "local request body limit exceeded" },
    { ...base, id: 4, status: 413, rawBytes: 5000, sentBytes: 1000, failureStage: "upstreamHttp", failureReason: "HTTP upstream returned status 413" },
  ] });
  const rows = requestStream.innerHTML.match(/<tr\b.*?<\/tr>/g) ?? [];
  assert.equal(rows.length, 4);
  assert.match(rows[0], /本地接收中断.*客户端在请求发送完成前断开了连接。.*已接收 2 B，未转发到上游/);
  assert.match(rows[1], /本地读取失败.*Turbo 未能完整读取本地请求/);
  assert.match(rows[2], /本地读取失败.*旧版 Turbo.*未转发到上游/);
  for (const row of rows.slice(0, 3)) assert.doesNotMatch(row, /上游返回状态码|上游原因|网络异常|内容过大/);
  assert.match(rows[3], /内容过大.*上游返回状态码 413/);
});

test("本地压缩失败显示出错的附图和未发送状态，区分上游 422", async () => {
  const failure = { id: 1, timestampMs: 1000, status: 422, result: "error", path: "/v1/responses",
    transport: "HTTP", route: "directHttp", rawBytes: 1000, sentBytes: 0,
    failureReason: "本地压缩失败，未发送请求。第 2 张附图的 Base64 数据无效" };
  const { requestStream } = await liveTailHarness({ recentRequests: [failure] });
  assert.match(requestStream.innerHTML, /本地压缩失败，未发送请求。第 2 张附图的 Base64 数据无效/);
  assert.doesNotMatch(requestStream.innerHTML, /上游返回状态码|上游原因|网络异常/);
  const remote = await liveTailHarness({ recentRequests: [{ ...failure, sentBytes: 500, failureReason: "invalid argument" }] });
  assert.match(remote.requestStream.innerHTML, /上游返回状态码 422/);
});

test("请求详情显示真实首帧/耗时并移除首字指标", async () => {
  const { requestStream } = await liveTailHarness({
    recentRequests: [{
      id: 1,
      timestampMs: 1_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "WS",
      route: "hybridWs",
      result: "success",
      firstFrameMs: 120,
      firstTokenMs: 420,
      durationMs: 1_800,
    }, {
      id: 2,
      timestampMs: 2_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "HTTP",
      route: "directHttp",
      result: "success",
      durationMs: 1_800,
    }] ,
  });
  const rows = requestStream.innerHTML.match(/<tr\b.*?<\/tr>/g) ?? [];
  assert.match(rows[0] ?? "", /<dt>首帧\/耗时<\/dt><dd>120 ms \/ 1\.8 s<\/dd>/);
  assert.match(rows[1] ?? "", /<dt>首帧\/耗时<\/dt><dd>— \/ 1\.8 s<\/dd>/);
  assert.doesNotMatch(rows[0] ?? "", /首字/);
});

test("子会话请求详情先显示父会话和会话名称，再显示监控序号", async () => {
  const { requestStream } = await liveTailHarness({
    recentRequests: [{
      id: 1,
      timestampMs: 1_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "WS",
      route: "hybridWs",
      result: "success",
      threadId: "thread-child",
      sessionId: "会话 04",
      connectionId: "连接 07",
    }],
    sessionNames: {
      "thread-child": { name: "子任务", parentName: "主任务", isSubagent: true },
    },
  });
  const detail = requestStream.innerHTML;
  const parentIndex = detail.indexOf("<dt>所属父会话</dt>");
  const nameIndex = detail.indexOf("<dt>会话名称</dt>");
  const sequenceIndex = detail.indexOf("<dt>会话/连接</dt>");
  assert.ok(parentIndex >= 0 && parentIndex < nameIndex && nameIndex < sequenceIndex);
  assert.match(detail, /<dt>所属父会话<\/dt><dd>主任务<\/dd>/);
  assert.match(detail, /<dt>会话名称<\/dt><dd>子任务<\/dd>/);
  assert.match(detail, /<dt>会话\/连接<\/dt><dd>— · —<\/dd>/);
  assert.doesNotMatch(detail, /04 · 07/);
});

test("策略走 HTTP 的请求在 hover 气泡中显示策略归入压缩 HTTP", async () => {
  const { requestStream } = await liveTailHarness({
    recentRequests: [{
      id: 2,
      timestampMs: 2_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "HTTP",
      route: "hybridPolicyHttp",
      result: "success",
      threadId: "thread-policy-test",
      durationMs: 1_200,
    }],
  });
  const html = requestStream.innerHTML;
  assert.match(html, /<span class="c-transport__detail"[^>]*>压缩 HTTP<\/span>/);
  assert.match(html, /<dt>路由<\/dt><dd>策略 → 压缩 HTTP<\/dd>/);
  assert.doesNotMatch(html, /会话\/连接|无需长连接/);
});

test("能力降级归入压缩 HTTP，详情省略会话和连接序号", async () => {
  const { requestStream } = await liveTailHarness({
    recentRequests: [{
      id: 1,
      timestampMs: 1_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "HTTP",
      route: "hybridCapabilityHttp",
      result: "success",
      threadId: "thread-test",
      durationMs: 1_800,
    }],
  });
  const html = requestStream.innerHTML;
  // 传输列显示为压缩 HTTP
  assert.match(html, /<span class="c-transport__detail"[^>]*>压缩 HTTP<\/span>/);
  // hover 气泡中显示 自动 → 压缩 HTTP
  assert.match(html, /<dt>路由<\/dt><dd>自动 → 压缩 HTTP<\/dd>/);
  assert.doesNotMatch(html, /会话\/连接|无需长连接/);
});

test("请求列表和详情共享整体字节数，两个压缩阶段首尾相接，图片文件单独计量", async () => {
  const { requestStream } = await liveTailHarness({
    recentRequests: [{
      id: 7, timestampMs: 2_000, status: 200, path: "/v1/responses", transport: "WS",
      model: "gpt-6.3-astra", reasoningEffort: "high", platformRequestId: "private-id-7",
      rawBytes: 10_210_000, bodyBytes: 5_220_000, sentBytes: 2_610_000,
      imageCompression: {
        count: 1, changed: 1, hits: 1, before: 4_000_000, after: 250_000, jsonAfter: 5_219_950,
        details: [{ from: "image/png", to: "image/jpeg", before: 4_000_000, after: 250_000, reason: "lossy", quality: 60, cached: true }],
      },
    }],
  });
  const html = requestStream.innerHTML;
  assert.match(html, /aria-describedby="request-detail-7">gpt-6.3-astra · high<\/code>/);
  assert.match(html, /<dt>请求端点<\/dt><dd>\/v1\/responses<\/dd>/);
  assert.match(html, /<dt>思考强度<\/dt><dd>high<\/dd>/);
  assert.equal(html.split("10.21→2.61 MB").length - 1, 2);
  assert.equal(html.split("74.4%").length - 1, 2);
  assert.match(html, /整体请求.*7\.60 MB.*74\.4%/);
  assert.match(html, /1\. 附图压缩.*10\.21→5\.22 MB.*4\.99 MB.*48\.9%.*2\. 请求体压缩.*5\.22→2\.61 MB.*2\.61 MB.*50\.0%/);
  assert.match(html, /附图文件.*4\.00→0\.25 MB.*93\.8%/);
  assert.match(html, /有损\^60.*缓存/);
  assert.match(html, /data-copy-request="7".*复制平台请求号/);
  assert.doesNotMatch(html, /private-id-7/);
});

test("附图明细区分保留原因并兼容旧记录", async () => {
  const details = ["metadata", "animated", "protectedPng", "colorType", "preserve"].map(reason => ({
    from: "image/png", to: "image/png", before: 1000, after: 1000, reason,
  }));
  const { requestStream } = await liveTailHarness({ recentRequests: [{
    id: 8, timestampMs: 2000, status: 200, path: "/v1/responses", transport: "HTTP",
    rawBytes: 8000, bodyBytes: 8000, sentBytes: 6100,
    imageCompression: { count: 5, changed: 0, hits: 0, before: 5000, after: 5000, details },
  }] });
  assert.match(requestStream.innerHTML, /保护元数据.*保留动图.*保留特殊 PNG.*保留原色深.*保留原图/s);
});

test("请求详情在监控快照到达后使用已建立的会话和连接序号", async () => {
  const connectionSnapshot = {
    currentConnections: 1,
    prewarm: 0,
    boundThreads: [{ id: "S007", threadId: "thread-child", activity: "down", idleSeconds: 0, reclaimPolicy: "threadEnd" }],
    transitions: [],
    recentClosed: [],
  };
  const request = {
    id: 1,
    timestampMs: 1_000,
    status: 200,
    path: "/v1/responses",
    rawBytes: 100,
    sentBytes: 50,
    transport: "WS",
    route: "hybridWs",
    result: "success",
    threadId: "thread-child",
    connectionId: "7",
  };
  const live = await liveTailHarness({
    enableTooltipRefresh: true,
    recentRequests: [request],
    connectionSnapshot,
    sessionNames: { "thread-child": { name: "子任务", parentName: "主任务", isSubagent: true } },
  });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.match(live.tooltipHtml(), /<dt>会话\/连接<\/dt><dd>01 · 01<\/dd>/);

  connectionSnapshot.boundThreads = [{ ...connectionSnapshot.boundThreads[0], id: "S008" }];
  await live.tick();
  assert.match(live.tooltipHtml(), /<dt>会话\/连接<\/dt><dd>01 · 01<\/dd>/);

  live.setRequests([]);
  await live.tick();
  live.setRequests([request]);
  await live.tick();
  assert.match(live.tooltipHtml(), /<dt>会话\/连接<\/dt><dd>01 · —<\/dd>/);
});

test("网络异常 Hover 和键盘聚焦会把提示定位在视口内", async () => {
  const { positionNetworkTooltip } = await liveTailHarness();

  assert.deepEqual(positionNetworkTooltip({
    viewportWidth: 1_280,
    triggerBounds: { top: 50, right: 1_200, bottom: 70 },
    tooltipBounds: { width: 420, height: 56 },
  }), {
    "--c-network-tooltip-left": "780px",
    "--c-network-tooltip-top": "79px",
  });

  assert.deepEqual(positionNetworkTooltip({
    eventType: "focusin",
    viewportWidth: 375,
    triggerBounds: { top: 700, right: 220, bottom: 718 },
    tooltipBounds: { width: 420, height: 56 },
  }), {
    "--c-network-tooltip-left": "16px",
    "--c-network-tooltip-top": "635px",
  });
});

test("详情较高且触发记录靠近底部时仍保持在视口内", async () => {
  const { positionNetworkTooltip } = await liveTailHarness();

  assert.deepEqual(positionNetworkTooltip({
    viewportWidth: 1_280,
    viewportHeight: 591,
    triggerBounds: { top: 280, right: 1_200, bottom: 298 },
    tooltipBounds: { width: 420, height: 360 },
  }), {
    "--c-network-tooltip-left": "780px",
    "--c-network-tooltip-top": "215px",
  });

  assert.deepEqual(positionNetworkTooltip({
    viewportWidth: 1_280,
    viewportHeight: 591,
    triggerBounds: { top: 280, right: 1_200, bottom: 298 },
    tooltipBounds: { width: 420, height: 800 },
  }), {
    "--c-network-tooltip-left": "780px",
    "--c-network-tooltip-top": "16px",
  });
});

test("传输方式详情紧贴单元格较宽的一侧，整列可连续悬停", async () => {
  const { positionNetworkTooltip } = await liveTailHarness();
  for (const [left, expected] of [[800, 360], [100, 220]]) {
    const placement = positionNetworkTooltip({
      viewportWidth: 1060,
      cellBounds: { left, right: left + 120, top: 600, bottom: 640 },
      triggerBounds: { left: left + 12, right: left + 80, top: 610, bottom: 630 },
      tooltipBounds: { width: 440, height: 400 },
    });
    assert.equal(placement["--c-network-tooltip-left"], expected + "px");
    assert.equal(placement["--c-network-tooltip-top"], "304px");
  }
});

test("请求详情 hover 时移出滚动容器并使用可见状态", async () => {
  const { positionNetworkTooltip } = await liveTailHarness();

  assert.deepEqual(positionNetworkTooltip({
    viewportWidth: 1_280,
    viewportHeight: 591,
    triggerBounds: { top: 436, right: 1_014, bottom: 452 },
    tooltipBounds: { width: 420, height: 124 },
    includePortal: true,
  }), {
    "--c-network-tooltip-left": "594px",
    "--c-network-tooltip-top": "303px",
    parentTag: "BODY",
    className: "is-visible",
  });
});

test("实时列表追加和轮换请求时保留已打开的详情，清空时关闭", async () => {
  const first = { id: 1, timestampMs: 1_000, path: "/v1/responses", transport: "HTTP", model: "original" };
  const second = { ...first, id: 2, model: "next" };
  const live = await liveTailHarness({ enableTooltipRefresh: true, recentRequests: [first] });
  live.hoverFirstDetail();
  live.setRequests([first, second]);
  await live.tick();
  assert.equal(live.tooltipParent(), "BODY");
  assert.match(live.requestStream.innerHTML, /data-request-id="2"/);
  live.setRequests([second]);
  await live.tick();
  assert.equal(live.tooltipParent(), "BODY");
  await live.click("clear-stream");
  assert.notEqual(live.tooltipParent(), "BODY");
});

test("已打开详情只通过状态轮询更新会话名称", async () => {
  const live = await liveTailHarness({
    enableTooltipRefresh: true,
    recentRequests: [{
      id: 1,
      timestampMs: 1_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "WS",
      route: "hybridWs",
      result: "success",
      threadId: "thread-1",
    }],
    sessionNames: { "thread-1": null },
  });

  live.hoverFirstDetail();
  live.setSessionNames({ "thread-1": { name: "代码审查" } });
  await live.tick();
  await new Promise((resolve) => setImmediate(resolve));

  assert.match(live.tooltipHtml(), /<dt>会话名称<\/dt><dd>代码审查<\/dd>/);
});

test("状态轮询收到后端会话名称更新时恢复请求详情", async () => {
  const live = await liveTailHarness({
    enableTooltipRefresh: true,
    recentRequests: [{
      id: 1,
      timestampMs: 1_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "WS",
      route: "hybridWs",
      result: "success",
      threadId: "thread-1",
    }],
    sessionNames: { "thread-1": null },
  });

  await new Promise((resolve) => setImmediate(resolve));
  assert.match(live.tooltipHtml(), /<dt>会话名称<\/dt><dd>-<\/dd>/);

  live.setSessionNames({ "thread-1": { name: "排查 Turbo 与 New API 耗时差距" } });
  await live.tick();

  assert.match(live.tooltipHtml(), /<dt>会话名称<\/dt><dd>排查 Turbo 与 New API 耗时差距<\/dd>/);
});

test("模型和传输方式文本共用请求详情 hover/focus 入口", async () => {
  const { requestStream } = await liveTailHarness({
    recentRequests: [{
      id: 1,
      timestampMs: 1_000,
      status: 200,
      path: "/v1/responses",
      rawBytes: 100,
      sentBytes: 50,
      transport: "WS",
      route: "hybridWs",
      result: "success",
    }],
  });
  assert.match(requestStream.innerHTML, /<tr class="c-request-row"[^>]*data-request-id="1"/);
  assert.doesNotMatch(requestStream.innerHTML, /<tr class="c-request-row"[^>]*tabindex="0"/);
  assert.match(requestStream.innerHTML, /<code class="c-transport__detail c-request-model" tabindex="0" aria-describedby="request-detail-1">/);
  assert.match(requestStream.innerHTML, /<span class="c-transport__detail"[^>]*tabindex="0" aria-describedby="request-detail-1">/);
  assert.match(requestStream.innerHTML, /id="request-detail-1" role="tooltip"><strong>请求详情<\/strong>/);
});

test("请求行空白处 hover 不显示详情，详情入口 hover 才显示", async () => {
  const { positionNetworkTooltip } = await liveTailHarness();
  const tooltip = { width: 240, height: 48 };
  const trigger = { top: 120, right: 320, bottom: 140 };

  assert.deepEqual(positionNetworkTooltip({ targetType: "row", tooltipBounds: tooltip, triggerBounds: trigger, viewportWidth: 1280 }), {});
  assert.notDeepEqual(positionNetworkTooltip({ targetType: "detail", tooltipBounds: tooltip, triggerBounds: trigger, viewportWidth: 1280 }), {});
});

test("状态读取失败时提供就地恢复和折叠技术详情", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const recovery = element();
  const title = element();
  const message = element();
  const action = element({ action: "open-config" });
  const details = element();
  const detail = element();
  const selectors = new Map([
    ["[data-live-recovery]", recovery],
    ["[data-live-recovery-title]", title],
    ["[data-live-recovery-message]", message],
    ["[data-live-recovery-action]", action],
    ["[data-live-recovery-details]", details],
    ["[data-live-recovery-detail]", detail],
  ]);
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelector(selector) { return selectors.get(selector) ?? null; },
    querySelectorAll() { return []; },
  };
  const window = {
    __TAURI__: { core: { invoke: async () => { throw new Error("socket closed"); } } },
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, Error, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(recovery.hidden, false);
  assert.equal(title.textContent, "本地服务离线");
  assert.match(message.textContent, /检查服务与上游/);
  assert.equal(action.dataset.action, "open-config");
  assert.equal(details.hidden, false);
  assert.equal(detail.textContent, "socket closed");
});

test("配置卡用接管图标替代成功标签，补充波形不改变真实验证数", async () => {
  const status = { serviceHealthy: true, configState: "managed", compressionEnabled: true,
    compressionVerified: true, websocketEnabled: true, websocketVerified: false, websocketZstdVerified: false };
  let managed = 0;
  const view = await liveRecoveryHarness(status, [], () => managed);
  assert.equal(view.states[3].textContent, "暂无接管");
  for (const n of [1, 2, 4, 12, 0]) {
    managed = n;
    view.agentsReady();
    assert.equal(view.strands.dataset.count, String(Math.min(5, 3 + n)));
    assert.equal(view.states[3].textContent, n ? "" : "暂无接管");
    assert.equal(view.states[2].textContent, "已生效");
    assert.equal(view.states[1].textContent, "通道可用，等待真实请求验证");
    assert.equal(view.strands.getAttribute("aria-label"), "3/5 项已验证");
  }
  const failed = await liveRecoveryHarness({ ...status, serviceHealthy: false, configState: "conflict" }, [], () => 5);
  assert.equal(failed.states[3].textContent, "配置冲突");
  assert.equal(failed.strands.dataset.count, "0");
  const http = await liveRecoveryHarness({ ...status, transportCapabilities: {
    writer: { allowed: true, transport: "http", reasonCode: "no_responses_websocket_channel" },
  } }, [{ rawModelId: "writer", apiFormat: "openai_responses" }], () => 4);
  assert.equal(http.strands.dataset.count, "5");
  assert.equal(http.strands.getAttribute("aria-label"), "3/3 项已验证");
  assert.equal(http.httpOnly.hidden, false);
});

test("Strands 数量跟随五项聚合状态转绿", async () => {
  // Given: 五项状态全部通过，随后 WebSocket zstd 失去验证。
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const strands = [element({ strands: "", count: "0" }), element({ strands: "", count: "0" })];
  const counts = [];
  let status = {
    serviceHealthy: true,
    configState: "managed",
    codexState: "active",
    desktopRestarted: true,
    restartRequired: false,
    compressionEnabled: true,
    compressionVerified: true,
    websocketEnabled: true,
    websocketVerified: true,
    websocketZstdVerified: true,
  };
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelector(selector) {
      return selector === "[data-strands]" ? strands[0] : null;
    },
    querySelectorAll(selector) { return selector === "[data-strands]" ? strands : []; },
  };
  let onTick;
  const window = {
    __TAURI__: { core: { invoke: async () => status } },
    TurboStrands: { setCount(count) { counts.push(count); } },
    location: { href: "tauri://localhost/?tab=config" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval(handler) { onTick = handler; },
  };

  // When: 首次状态渲染完成。
  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));

  // Then: 五项全绿时显示五条。
  assert.equal(counts.at(-1), 5);
  assert.deepEqual(strands.map((canvas) => canvas.dataset.count), ["5", "5"]);

  // When: 新一轮状态使 WebSocket 聚合项不再全绿。
  status = { ...status, websocketZstdVerified: false };
  await onTick();

  // Then: 只保留其余四条。
  assert.equal(counts.at(-1), 4);
  assert.deepEqual(strands.map((canvas) => canvas.dataset.count), ["4", "4"]);
});

test("连接摘要持续刷新且两个入口共享面板状态", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const trigger = element({ action: "toggle-connections" });
  trigger.focused = false;
  trigger.focus = () => { trigger.focused = true; };
  trigger.closest = (selector) => selector === "[data-action]" ? trigger : null;
  const panel = motionElement({ connectionPanel: "" }, true);
  const panelClasses = new Set();
  panel.classList = {
    add(name) { panelClasses.add(name); },
    remove(name) { panelClasses.delete(name); },
  };
  panel.getBoundingClientRect = () => ({ height: 400 });
  const summaryTrigger = motionElement({ action: "toggle-connections", connectionSummaryTrigger: "" });
  summaryTrigger.getBoundingClientRect = () => {
    const translated = Number(String(summaryTrigger.style.transform || "").match(/translate3d\(0, (-?[\d.]+)px,/u)?.[1] || 0);
    const panelInFlow = !panel.hidden
      && !panelClasses.has("is-closing")
      && !panelClasses.has("is-drag-preview");
    return { top: (panelInFlow ? 458 : 58) + translated };
  };
  summaryTrigger.focused = false;
  summaryTrigger.focus = () => { summaryTrigger.focused = true; };
  summaryTrigger.closest = (selector) => selector === "[data-action]" ? summaryTrigger : null;
  const dock = element({ connectionDock: "" });
  dock.offsetWidth = 456;
  let dockOffset = "0px";
  dock.style.setProperty = (name, value) => {
    if (name === "--connection-dock-offset") dockOffset = value;
  };
  dock.classList = { add() {}, remove() {} };
  const grip = summaryTrigger;
  const gripHandlers = new Map();
  grip.addEventListener = (type, handler) => gripHandlers.set(type, handler);
  grip.setPointerCapture = () => {};
  grip.releasePointerCapture = () => {};
  const total = element({ connectionTotal: "" });
  const summaryUp = element({ connectionSummary: "up" });
  const summaryDown = element({ connectionSummary: "down" });
  const summaryIdle = element({ connectionSummary: "idle" });
  const prewarmCount = element({ connectionCount: "prewarm" });
  const boundCount = element({ connectionCount: "bound" });
  const transitionCount = element({ connectionCount: "transitions" });
  const closedCount = element({ connectionCount: "closed" });
  const prewarm = element({ connectionList: "prewarm" });
  const bound = element({ connectionList: "bound" });
  const transitions = element({ connectionList: "transitions" });
  let transitionHtml = "";
  let transitionDetails = [];
  Object.defineProperty(transitions, "innerHTML", {
    get() { return transitionHtml; },
    set(value) {
      transitionHtml = String(value);
      transitionDetails = Array.from(
        transitionHtml.matchAll(/data-transition-id="([^"]+)"/gu),
        (match) => ({ dataset: { transitionId: match[1] }, open: false }),
      );
    },
  });
  transitions.querySelectorAll = (selector) => selector === "details[open][data-transition-id]"
    ? transitionDetails.filter((item) => item.open)
    : transitionDetails;
  const closed = element({ connectionList: "closed" });
  const closedDensitySession = element({ autoDensity: "", threadId: "thread-12345678-alpha" });
  closedDensitySession.dataset.density = "full";
  const measuredPart = (kind, fullWidth, compactWidth = fullWidth) => ({
    kind,
    get scrollWidth() {
      return closedDensitySession.dataset.density === "compact" ? compactWidth : fullWidth;
    },
    getBoundingClientRect() {
      return { width: Math.min(8, this.scrollWidth) };
    },
  });
  const measuredChip = () => ({
    kind: "chip",
    children: [
      measuredPart("icon", 10),
      measuredPart("name", 50, 14),
      measuredPart("glyph", 12),
      measuredPart("hover", 180),
    ],
  });
  const closedConnections = {
    kind: "connections",
    clientWidth: 80,
    children: [measuredChip(), measuredChip()],
  };
  closedDensitySession.querySelector = (selector) => selector === ".c-connection-session__connections"
    ? closedConnections
    : null;
  closed.querySelectorAll = (selector) => selector === "[data-auto-density]"
    ? [closedDensitySession]
    : [];
  const message = element({ connectionMessage: "" });
  message.hidden = true;
  const selectors = new Map([
    ["[data-connection-panel]", panel],
    ["[data-connection-dock]", dock],
    ["[data-connection-grip]", grip],
    ["[data-connection-total]", total],
    ['[data-connection-summary="up"]', summaryUp],
    ['[data-connection-summary="down"]', summaryDown],
    ['[data-connection-summary="idle"]', summaryIdle],
    ['[data-connection-count="prewarm"]', prewarmCount],
    ['[data-connection-count="bound"]', boundCount],
    ['[data-connection-count="transitions"]', transitionCount],
    ['[data-connection-count="closed"]', closedCount],
    ['[data-connection-list="prewarm"]', prewarm],
    ['[data-connection-list="bound"]', bound],
    ['[data-connection-list="transitions"]', transitions],
    ['[data-connection-list="closed"]', closed],
    ["[data-connection-message]", message],
    ["[data-connection-summary-trigger]", summaryTrigger],
    ['[data-action="toggle-connections"]', summaryTrigger],
  ]);
  const invoked = [];
  const snapshot = {
    currentConnections: 10,
    prewarm: 2,
    boundThreads: [
      { id: "S001", threadId: "thread-12345678-alpha", activity: "down", idleSeconds: 0, reclaimPolicy: "threadEnd" },
      { id: "S002", threadId: "thread-12345678-alpha", activity: "idle", idleSeconds: 18, reclaimPolicy: "threadEnd" },
      { id: "S004", threadId: "thread-12345678-beta", activity: "up", idleSeconds: 0, reclaimPolicy: "threadEnd" },
      { id: "S010", threadId: "thread-12345678-gamma", activity: "down", idleSeconds: 0, reclaimPolicy: "threadEnd" },
      { id: "S011", threadId: "thread-12345678-gamma", activity: "idle", idleSeconds: 4, reclaimPolicy: "threadEnd" },
      { id: "S012", threadId: "thread-12345678-gamma", activity: "up", idleSeconds: 0, reclaimPolicy: "threadEnd" },
    ],
    transitions: [
      { id: "T003", threadId: "thread-12345678-alpha", connectionId: "S005", label: "恢复绑定连接", stage: "等待可用连接", detail: "上游关闭", elapsedSeconds: 2 },
      { id: "T007", threadId: "thread-12345678-alpha", connectionId: "S007", label: "建立绑定连接", stage: "正在握手", detail: "等待上游确认", elapsedSeconds: 1 },
    ],
    recentClosed: [
      { id: "C001", threadId: "thread-12345678-alpha", connectionId: "S003", reason: "上游连接关闭", agoSeconds: 8, normal: false },
      { id: "C004", threadId: "thread-12345678-alpha", connectionId: "S001", reason: "连接空闲关闭", agoSeconds: 6, normal: true },
      { id: "C002", threadId: "thread-12345678-alpha", connectionId: "S006", reason: "连接恢复失败", agoSeconds: 4, normal: false },
      { id: "C003", threadId: "thread-released", connectionId: "S009", reason: "Codex 线程结束", agoSeconds: 3, normal: true },
    ],
  };
  const sessionNames = {
    "thread-12345678-alpha": { name: "Nash", parentName: "Turbo 主会话", isSubagent: true, model: "gpt-5.3-codex" },
    "thread-12345678-beta": null,
    "thread-released": { name: "已结束会话", parentName: null, isSubagent: false },
  };
  let onClick;
  let onKeydown;
  let onTick;
  const document = {
    hidden: false,
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) {
      if (type === "click") onClick = handler;
      if (type === "keydown") onKeydown = handler;
    },
    querySelector(selector) { return selectors.get(selector) ?? null; },
    querySelectorAll(selector) {
      if (selector === '[data-action="toggle-connections"]') return [summaryTrigger, trigger];
      if (selector === "[data-action]") return [trigger];
      return [];
    },
  };
  const window = {
    __TAURI__: { core: { invoke: async (command) => {
      invoked.push(command);
      return { serviceHealthy: true, configState: "managed", trafficWindows: [], recentRequests: [], sessionNames, connectionSnapshot: snapshot };
    } } },
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: false }),
    innerWidth: 1_000,
    addEventListener() {},
    setInterval(handler) { onTick = handler; },
  };
  let styleReads = 0;
  const getComputedStyle = (target) => {
    styleReads += 1;
    if (target.kind === "connections") return { columnGap: "5px" };
    if (target.kind === "chip") return { columnGap: "5px", paddingLeft: "4px", paddingRight: "4px" };
    if (target.kind === "hover") return { display: "grid", position: "absolute" };
    if (target.kind === "name" && closedDensitySession.dataset.density === "state-only") {
      return { display: "none", position: "static" };
    }
    return { display: "block", position: "static" };
  };

  await runApp(source, { document, Error, window, URL, Intl, getComputedStyle });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(invoked, ["get_app_status"]);
  assert.equal(summaryUp.textContent, "2");
  assert.equal(summaryDown.textContent, "2");
  assert.equal(summaryIdle.textContent, "2");
  assert.equal(summaryTrigger.dataset.tooltip, "左右拖动移动 · 点击或下拉展开");
  assert.match(summaryTrigger.attributes.get("aria-label"), /点击或下拉展开连接检查器/);

  gripHandlers.get("pointerdown")({ button: 0, pointerId: 0, clientX: 100, clientY: 100, preventDefault() {} });
  gripHandlers.get("pointermove")({ pointerId: 0, clientX: 140, clientY: 100, preventDefault() {} });
  gripHandlers.get("pointerup")({ pointerId: 0, clientX: 140, clientY: 100 });
  assert.equal(dockOffset, "40px");
  assert.equal(panel.hidden, true);
  gripHandlers.get("click")({ preventDefault() {}, stopPropagation() {} });
  gripHandlers.get("keydown")({ key: "Home", preventDefault() {} });
  assert.equal(dockOffset, "0px");

  onClick({ target: summaryTrigger });
  await new Promise((resolve) => setImmediate(resolve));
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(panel.hidden, false);
  assert.equal(panel.attributes.get("aria-hidden"), "false");
  assert.equal(dock.dataset.open, "true");
  assert.equal(dock.dataset.phase, "opening");
  assert.deepEqual(
    Array.from(summaryTrigger.animations.at(-1).keyframes, (frame) => frame.transform),
    ["translate3d(0, -400px, 0)", "translate3d(0, -72px, 0)", "translate3d(0, 0, 0)"],
  );
  assert.deepEqual(
    Array.from(panel.animations.at(-1).keyframes, (frame) => frame.clipPath),
    ["inset(0 0 100% 0 round 14px)", "inset(0 0 18% 0 round 14px)", "inset(0 0 0 0 round 14px)"],
  );
  panel.animations.at(-1).onfinish();
  assert.equal(dock.dataset.phase, "open");
  assert.equal(trigger.attributes.get("aria-expanded"), "true");
  assert.equal(summaryTrigger.attributes.get("aria-expanded"), "true");
  assert.equal(total.textContent, "10");
  assert.match(prewarm.innerHTML, /<strong>P01<\/strong>[\s\S]*?<dt>状态<\/dt><dd>空白预热<\/dd>[\s\S]*?<dt>回收<\/dt><dd>容量压力时回收<\/dd>/);
  assert.match(bound.innerHTML, /data-thread-id="thread-12345678-alpha"/);
  assert.match(bound.innerHTML, /data-density="compact"[^>]*data-thread-id="thread-12345678-alpha"/);
  assert.match(bound.innerHTML, /data-density="full"[^>]*data-thread-id="thread-12345678-beta"/);
  assert.match(bound.innerHTML, /data-density="state-only"[^>]*data-thread-id="thread-12345678-gamma"/);
  assert.match(bound.innerHTML, /data-short-name="01"[^>]*>连接 01<\/strong>/);
  assert.match(bound.innerHTML, /data-thread-id="thread-12345678-alpha"[^>]*>[\s\S]*?会话 01[\s\S]*?×2[\s\S]*?c-connection-session__separator[\s\S]*?连接 01[\s\S]*?连接 02/);
  assert.match(bound.innerHTML, /data-thread-id="thread-12345678-beta"[^>]*>[\s\S]*?会话 02/);
  assert.match(bound.innerHTML, /c-connection-session__summary"[^>]*aria-label="会话 01，子会话，2 条连接，发送 0，接收 1，空闲 1"[^>]*>\s*<svg class="c-session-icon"/);
  const boundSessionHoverMarkup = bound.innerHTML.match(/<span class="c-hover-card" aria-hidden="true"><strong>会话 01<\/strong>[\s\S]*?<\/span>/)?.[0] ?? "";
  const parentIndex = boundSessionHoverMarkup.indexOf("<dt>所属父会话</dt>");
  const nameIndex = boundSessionHoverMarkup.indexOf("<dt>会话名称</dt>");
  assert.ok(parentIndex >= 0 && parentIndex < nameIndex);
  assert.match(boundSessionHoverMarkup, /<dt>所属父会话<\/dt><dd>Turbo 主会话<\/dd><\/div><div><dt>会话名称<\/dt><dd>Nash<\/dd><\/div><div><dt>会话类型<\/dt><dd>子会话<\/dd>/);
  const boundSessionHover = boundSessionHoverMarkup;
  assert.match(boundSessionHover, /<dt>模型<\/dt><dd>gpt-5.3-codex<\/dd>/);
  assert.match(boundSessionHover, /<dt>会话 ID<\/dt><dd>thread-12345678-alpha<\/dd>/);
  assert.match(bound.innerHTML, /data-thread-id="thread-12345678-alpha"[^>]*>[\s\S]*?<svg class="c-session-icon" data-connection-state="active" data-session-kind="subagent"[\s\S]*?c-session-icon__branch/);
  assert.match(bound.innerHTML, /<svg class="c-session-icon"[^>]*><path d="M3 1\.75h8[^>]*\/><\/svg>/);
  assert.doesNotMatch(bound.innerHTML, /<svg class="c-session-icon"[^>]*>[\s\S]*?<rect/);
  const betaStart = bound.innerHTML.indexOf('data-thread-id="thread-12345678-beta"');
  const gammaStart = bound.innerHTML.indexOf('data-thread-id="thread-12345678-gamma"');
  assert.match(bound.innerHTML.slice(betaStart, gammaStart), /<dt>会话名称<\/dt><dd>-<\/dd>/);
  assert.match(bound.innerHTML.slice(gammaStart), /<dt>会话名称<\/dt><dd>-<\/dd>/);
  assert.match(bound.innerHTML, /data-connection-id="S001"[\s\S]*?连接 01/);
  assert.match(bound.innerHTML, /data-connection-id="S002"[\s\S]*?连接 02/);
  assert.match(bound.innerHTML, /c-connection-chip[^>]*data-connection-id="S001"[\s\S]*?<i class="c-ws-icon"/);
  const boundConnectionHover = bound.innerHTML.match(/data-connection-id="S001"[\s\S]*?<span class="c-hover-card"[^>]*>[\s\S]*?<\/span>/)?.[0] ?? "";
  assert.match(boundConnectionHover, /<dt>连接 ID<\/dt><dd>S001<\/dd>/);
  assert.doesNotMatch(boundConnectionHover, /线程 ID|会话 ID|thread-12345678-alpha/);
  assert.doesNotMatch(bound.innerHTML, /c-session-pin|c-connection-session__metric|data-action="pin-session"/);
  assert.doesNotMatch(bound.innerHTML, /线程 12345678/);
  assert.match(bound.innerHTML, /<svg class="c-connection-idle" viewBox="0 0 18 14" data-direction="up-right"[^>]*>(?:<path[^>]* \/>){3}<\/svg>/);
  assert.doesNotMatch(bound.innerHTML, /zzz/);
  assert.match(bound.innerHTML, /随线程结束回收/);
  assert.equal((transitions.innerHTML.match(/<details/g) ?? []).length, 2);
  assert.match(transitions.innerHTML, /data-transition-id="T003"[\s\S]*?会话 01 · 连接 03/);
  assert.match(transitions.innerHTML, /data-transition-id="T007"[\s\S]*?会话 01 · 连接 04/);
  assert.doesNotMatch(transitions.innerHTML, /transition-session|×2/);
  assert.match(closed.innerHTML, /data-thread-id="thread-12345678-alpha"[^>]*>[\s\S]*?c-session-icon" data-connection-state="active"[\s\S]*?<dt>会话状态<\/dt><dd>仍在绑定<\/dd>/);
  assert.match(closed.innerHTML, /data-thread-id="thread-12345678-alpha"[^>]*>[\s\S]*?会话 01[\s\S]*?×3[\s\S]*?c-connection-session__separator[\s\S]*?data-connection-event-id="C004"[\s\S]*?data-connection-event-id="C001"[\s\S]*?data-connection-event-id="C002"/);
  assert.match(closed.innerHTML, /data-thread-id="thread-released"[^>]*>[\s\S]*?c-session-icon" data-connection-state="closed"[\s\S]*?<dt>会话状态<\/dt><dd>已释放<\/dd>/);
  const closedSessionHover = closed.innerHTML.match(/<span class="c-hover-card"[^>]*><strong>会话 01<\/strong>[\s\S]*?<\/span>/)?.[0] ?? "";
  assert.match(closedSessionHover, /会话名称|会话类型|所属父会话|Turbo 主会话/);
  assert.match(closedSessionHover, /<dt>会话 ID<\/dt><dd>thread-12345678-alpha<\/dd>/);
  assert.match(closed.innerHTML, /data-connection-id="S003"[\s\S]*?连接 05/);
  assert.match(closed.innerHTML, /data-connection-id="S006"[\s\S]*?连接 06/);
  assert.match(closed.innerHTML, /data-connection-event-id="C001"/);
  assert.match(closed.innerHTML, /data-connection-event-id="C002"/);
  assert.match(closed.innerHTML, /data-connection-event-id="C003"/);
  assert.match(closed.innerHTML, /上游连接关闭/);
  assert.match(closed.innerHTML, /连接恢复失败/);
  assert.match(closed.innerHTML, /data-auto-density[^>]*data-density="full"/);
  assert.equal(closedDensitySession.dataset.density, "state-only");

  const readsAfterFirstLayout = styleReads;
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(styleReads, readsAfterFirstLayout);

  closedConnections.clientWidth = 120;
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(closedDensitySession.dataset.density, "compact");

  closedConnections.clientWidth = 200;
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(closedDensitySession.dataset.density, "full");

  gripHandlers.get("pointerdown")({ button: 0, pointerId: 1, clientX: 100, clientY: 100, preventDefault() {} });
  gripHandlers.get("pointermove")({ pointerId: 1, clientX: 170, clientY: 100, preventDefault() {} });
  gripHandlers.get("pointerup")({ pointerId: 1, clientX: 170, clientY: 100 });
  assert.equal(dockOffset, "70px");
  gripHandlers.get("click")({ preventDefault() {} });
  assert.equal(panel.hidden, false);

  gripHandlers.get("pointerdown")({ button: 0, pointerId: 2, clientX: 170, clientY: 100, preventDefault() {} });
  gripHandlers.get("pointermove")({ pointerId: 2, clientX: 170, clientY: 64, preventDefault() {} });
  assert.equal(dock.dataset.phase, "dragging-close");
  assert.equal(panelClasses.has("is-drag-preview"), true);
  assert.equal(summaryTrigger.style.transform, "translate3d(0, 364px, 0)");
  assert.equal(panel.style.clipPath, "inset(0 0 9% 0 round 14px)");
  gripHandlers.get("pointerup")({ pointerId: 2, clientX: 170, clientY: 64 });
  assert.equal(panel.hidden, false);
  assert.equal(panel.attributes.get("aria-hidden"), "true");
  assert.equal(dock.dataset.open, "false");
  assert.equal(dock.dataset.phase, "closing");
  assert.equal(panelClasses.has("is-closing"), true);
  assert.deepEqual(
    Array.from(summaryTrigger.animations.at(-1).keyframes, (frame) => frame.transform),
    ["translate3d(0, 364px, 0)", "translate3d(0, 65.52px, 0)", "translate3d(0, 0, 0)"],
  );
  const closingClipPaths = Array.from(panel.animations.at(-1).keyframes, (frame) => frame.clipPath);
  assert.ok(Math.abs(Number(closingClipPaths[0].match(/inset\(0 0 ([\d.]+)%/u)?.[1]) - 9) < 0.001);
  assert.equal(closingClipPaths[1], "inset(0 0 100% 0 round 14px)");
  panel.animations.at(-1).onfinish();
  assert.equal(panel.hidden, true);
  assert.equal(dock.dataset.phase, "closed");
  assert.equal(panelClasses.has("is-closing"), false);
  gripHandlers.get("click")({ preventDefault() {} });

  gripHandlers.get("pointerdown")({ button: 0, pointerId: 3, clientX: 170, clientY: 100, preventDefault() {} });
  gripHandlers.get("pointermove")({ pointerId: 3, clientX: 170, clientY: 300, preventDefault() {} });
  assert.equal(panel.hidden, false);
  assert.equal(dock.dataset.phase, "dragging-open");
  assert.equal(panelClasses.has("is-drag-preview"), true);
  assert.equal(summaryTrigger.style.transform, "translate3d(0, 200px, 0)");
  assert.equal(panel.style.clipPath, "inset(0 0 50% 0 round 14px)");
  gripHandlers.get("pointerup")({ pointerId: 3, clientX: 170, clientY: 300 });
  assert.equal(dock.dataset.open, "true");
  assert.equal(dock.dataset.phase, "opening");
  assert.equal(panelClasses.has("is-drag-preview"), false);
  assert.deepEqual(
    Array.from(panel.animations.at(-1).keyframes, (frame) => frame.clipPath),
    ["inset(0 0 50% 0 round 14px)", "inset(0 0 0 0 round 14px)"],
  );
  panel.animations.at(-1).onfinish();
  assert.equal(dock.dataset.phase, "open");
  gripHandlers.get("click")({ preventDefault() {}, stopPropagation() {} });

  onClick({ target: summaryTrigger });
  assert.equal(panel.hidden, false);
  assert.deepEqual(
    Array.from(panel.animations.at(-1).keyframes, (frame) => frame.clipPath),
    ["inset(0 0 0 0 round 14px)", "inset(0 0 82% 0 round 14px)", "inset(0 0 100% 0 round 14px)"],
  );
  panel.animations.at(-1).onfinish();
  assert.equal(panel.hidden, true);

  onClick({ target: trigger });
  assert.equal(panel.hidden, false);
  assert.equal(summaryTrigger.attributes.get("aria-expanded"), "true");
  onClick({ target: trigger });
  assert.equal(panel.hidden, false);
  assert.equal(summaryTrigger.attributes.get("aria-expanded"), "false");
  panel.animations.at(-1).onfinish();
  assert.equal(panel.hidden, true);
  onClick({ target: trigger });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(panel.hidden, false);

  // Given/When: 同一会话当前只剩空闲绑定。
  snapshot.boundThreads[0].activity = "idle";
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));

  // Then: 近期关闭的会话图标与绑定区域复用同一个蓝色状态。
  assert.match(bound.innerHTML, /data-thread-id="thread-12345678-alpha"[^>]*>[\s\S]*?c-session-icon" data-connection-state="bound"/);
  assert.match(closed.innerHTML, /data-thread-id="thread-12345678-alpha"[^>]*>[\s\S]*?c-session-icon" data-connection-state="bound"/);

  transitionDetails[0].open = true;
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(invoked.at(-1), "get_app_status");
  assert.equal(transitionDetails[0].dataset.transitionId, "T003");
  assert.equal(transitionDetails[0].open, true);

  // Given: 会话仍存在，恢复中的连接取代已经关闭的低号连接。
  snapshot.boundThreads = [
    snapshot.boundThreads[1],
    { id: "S005", threadId: "thread-12345678-alpha", activity: "up", idleSeconds: 0, reclaimPolicy: "threadEnd" },
    snapshot.boundThreads[2],
  ];
  snapshot.transitions = [];
  snapshot.recentClosed = [];
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));

  // Then: 同一物理连接从恢复区进入绑定区后沿用原编号。
  assert.match(bound.innerHTML, /data-connection-id="S005"[\s\S]*?连接 03/);

  // Given: 会话 01 完全离开三个区域，随后出现新线程。
  snapshot.boundThreads = [snapshot.boundThreads[2]];
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));
  snapshot.boundThreads = [
    snapshot.boundThreads[0],
    { id: "S006", threadId: "thread-new", activity: "idle", idleSeconds: 1, reclaimPolicy: "threadEnd" },
  ];
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));

  // Then: 原会话 02 保号，新线程复用最低空闲的会话 01。
  assert.match(bound.innerHTML, /data-thread-id="thread-12345678-beta"[^>]*>[\s\S]*?会话 02/);
  assert.match(bound.innerHTML, /data-thread-id="thread-new"[^>]*>[\s\S]*?会话 01/);

  // Given/When: 后端滚动升级期间返回不含 currentConnections 的旧快照。
  delete snapshot.currentConnections;
  snapshot.prewarm = 3;
  snapshot.boundThreads = snapshot.boundThreads.slice(0, 1);
  await onTick();
  await new Promise((resolve) => setImmediate(resolve));

  // Then: 前端继续以预热加绑定数量显示兼容总数。
  assert.equal(total.textContent, "4");

  onKeydown({ key: "Escape", target: { closest: () => null } });
  assert.equal(panel.hidden, false);
  assert.equal(trigger.attributes.get("aria-expanded"), "false");
  assert.equal(trigger.focused, true);
  panel.animations.at(-1).onfinish();
  assert.equal(panel.hidden, true);
});

test("绑定会话双列且近期关闭保持单列", async () => {
  const html = await readFile(new URL("../src/index.html", import.meta.url), "utf8");
  const css = await readFile(new URL("../src/styles.css", import.meta.url), "utf8");
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");

  assert.ok(html.indexOf("data-connection-panel") < html.indexOf("data-connection-summary-trigger"));
  assert.match(html, /data-connection-summary-trigger[^>]*data-connection-grip/);
  assert.doesNotMatch(html, /close-connections|c-connection-grip/);
  assert.match(css, /data-connection-group="bound"[^}]*c-connection-sessions[^}]*grid-template-columns:\s*repeat\(2,\s*minmax\(0,\s*1fr\)\)/s);
  assert.match(css, /data-connection-group="closed"[^}]*c-connection-sessions[^}]*grid-template-columns:\s*minmax\(0,\s*1fr\)/s);
  assert.match(css, /c-connection-session__connections\s*>\s*\.c-connection-chip[^}]*flex:\s*1 1 0/s);
  assert.match(css, /\.c-connection-inspector\s*{[^}]*max-height:\s*calc\(100dvh[^}]*overflow-y:\s*auto[^}]*scrollbar-width:\s*none/s);
  assert.match(css, /\.c-connection-inspector::\-webkit-scrollbar\s*{[^}]*display:\s*none/s);
  assert.match(html, /c-connection-inspector__header[^>]*>[\s\S]*?<h2[^>]*><span class="c-connection-inspector__live">LIVE<\/span><span>WebSocket 连接<\/span><em>当前 <strong data-connection-total>0<\/strong> 条<\/em><\/h2>/);
  assert.match(css, /\.c-connection-dock\[data-open="true"\] \.c-connection-summary,\s*\.c-connection-dock\[data-phase="dragging-open"\] \.c-connection-summary,\s*\.c-connection-dock\[data-phase="dragging-close"\] \.c-connection-summary\s*{[^}]*gap:\s*7px[^}]*min-height:\s*var\(--turbo-connection-summary-open-height\)[^}]*padding:\s*0 9px 6px/s);
  assert.match(css, /\.c-connection-summary::after\s*{[^}]*width:\s*28px[^}]*height:\s*2px[^}]*opacity:\s*0[^}]*content:\s*""/s);
  assert.match(css, /data-open="false"\]\[data-phase="closed"\] \.c-connection-summary:hover::before[^}]*opacity:\s*1[^}]*visibility:\s*visible/s);
  assert.match(css, /data-open="true"\] \.c-connection-summary:hover::after[^}]*background:\s*var\(--c-accent\)[^}]*opacity:\s*1/s);
  assert.match(css, /\.c-connection-inspector\.is-closing,\s*\.c-connection-inspector\.is-drag-preview\s*{[^}]*position:\s*absolute[^}]*pointer-events:\s*none/s);
  assert.match(source, /previousSummaryTop[\s\S]*nextSummaryTop[\s\S]*translate3d\(0, \$\{shift\}px, 0\)/);
  assert.match(source, /dock\.dataset\.phase\s*=\s*connectionPanelOpen\s*\?\s*"opening"[\s\S]*?"closing"[\s\S]*?"closed"/);
  assert.match(source, /Math\.hypot\(deltaX, deltaY\)\s*>\s*3[\s\S]*drag\.axis\s*=\s*Math\.abs\(deltaX\)\s*>\s*Math\.abs\(deltaY\)\s*\?\s*"x"\s*:\s*"y"/);
  assert.match(source, /applyVerticalProgress\(\(drag\.startedOpen\s*\?\s*1\s*:\s*0\)\s*\+\s*deltaY\s*\/\s*drag\.panelHeight\)/);
  assert.match(source, /distance\s*>\s*-CONNECTION_DRAG_THRESHOLD_PX[\s\S]*distance\s*>=\s*CONNECTION_DRAG_THRESHOLD_PX/);
  assert.doesNotMatch(css, /\.c-connection-inspector\.is-overflowing/);
  assert.doesNotMatch(source, /close-connections/);
});

test("连续连接快照保留稳定节点、焦点和展开状态", async () => {
  const source = await readFile(new URL("../src/connection-dom.js", import.meta.url), "utf8");
  const clearedTimers = [];
  const document = {
    createElement() { return null; },
  };
  const window = {
    setTimeout() { return 7; },
    clearTimeout(timer) { clearedTimers.push(timer); },
  };

  vm.runInNewContext(source, { document, window, Intl });
  const { reconcileChildren } = window.TurboConnectionDOM;

  const connection = domNode("span", { "data-connection-key": "connection:S001" }, [textNode("空闲 18 秒")]);
  const transition = domNode("details", { "data-connection-key": "transition:S003" }, [textNode("恢复中 2 秒")]);
  transition.open = true;
  const session = domNode("div", { "data-connection-key": "bound:thread-alpha" }, [connection, transition]);
  const list = domNode("div", {}, [session]);
  const focusedNode = connection;
  const next = domNode("div", {}, [
    domNode("div", { "data-connection-key": "bound:thread-alpha" }, [
      domNode("span", { "data-connection-key": "connection:S001" }, [textNode("空闲 19 秒")]),
      domNode("span", { "data-connection-key": "connection:S002" }, [textNode("正在接收")]),
      domNode("details", { "data-connection-key": "transition:S003" }, [textNode("恢复中 3 秒")]),
    ]),
  ]);

  reconcileChildren(list, next);

  assert.equal(list.firstChild, session);
  assert.equal(session.childNodes[0], focusedNode);
  assert.equal(focusedNode.firstChild.nodeValue, "空闲 19 秒");
  assert.equal(session.childNodes[2], transition);
  assert.equal(transition.open, true);
  assert.equal(transition.firstChild.nodeValue, "恢复中 3 秒");

  reconcileChildren(list, domNode("div"));
  assert.equal(list.firstChild, session);
  assert.equal(session.classList.contains("is-leaving"), true);
  assert.equal(session.inert, true);

  reconcileChildren(list, next);
  assert.equal(list.firstChild, session);
  assert.equal(session.classList.contains("is-leaving"), false);
  assert.equal(session.inert, false);
  assert.equal(session.getAttribute("aria-hidden"), null);
  assert.deepEqual(clearedTimers, [7]);
});

test("非 AI Cove 上游接管后仍持续显示兼容性警告", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const warning = element({ visible: "non-ai-cove" });
  const confirm = element({ visible: "confirm-non-ai-cove", action: "confirm-non-ai-cove" });
  const tabs = [element({ tab: "config" }), element({ tab: "runtime" })];
  const panels = [element({ panel: "config" }), element({ panel: "runtime" })];
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelectorAll(selector) {
      if (selector === "[data-visible]") return [warning, confirm];
      if (selector === "[data-tab]") return tabs;
      if (selector === "[data-panel]") return panels;
      return [];
    },
  };
  const window = {
    __TAURI__: {
      core: {
        invoke: async () => ({
          configState: "managed",
          serviceHealthy: true,
          aiCoveUpstream: false,
          upstream: "https://example.com/v1",
        }),
      },
    },
    location: { href: "tauri://localhost/?tab=config" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(warning.hidden, false);
  assert.equal(confirm.hidden, true);
});

test("本机回环上游显示 AI Cove 修复入口而不是通用重试", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const genericWarning = element({ visible: "non-ai-cove" });
  const repair = element({ visible: "ai-cove-upstream" });
  const retry = element({ visible: "retry" });
  const tabs = [element({ tab: "config" }), element({ tab: "runtime" })];
  const panels = [element({ panel: "config" }), element({ panel: "runtime" })];
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelectorAll(selector) {
      if (selector === "[data-visible]") return [genericWarning, repair, retry];
      if (selector === "[data-tab]") return tabs;
      if (selector === "[data-panel]") return panels;
      return [];
    },
  };
  const window = {
    __TAURI__: {
      core: {
        invoke: async () => ({
          configState: "blocked",
          aiCoveUpstream: false,
          aiCoveUpstreamFixAvailable: true,
          upstream: "—",
        }),
      },
    },
    location: { href: "tauri://localhost/?tab=config" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(genericWarning.hidden, true);
  assert.equal(repair.hidden, false);
  assert.equal(retry.hidden, true);
});

test("页面切换按方向进入、实时页固定连接摘要不参与变换且保留面板状态", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const tabs = [element({ tab: "live" }), element({ tab: "statistics" }), element({ tab: "config" })];
  const indicator = motionElement();
  indicator.parentElement = tabs[0];
  indicator.getBoundingClientRect = () => indicator.parentElement.getBoundingClientRect();
  const labels = tabs.map(() => motionElement());
  const strip = {
    getAnimations: () => indicator.animations.concat(labels.flatMap((label) => label.animations)),
    querySelectorAll: (selector) => selector === ".turbo-tab-label" ? labels : [],
  };
  tabs.forEach((tab, index) => {
    tab.parentElement = strip;
    tab.append = (child) => { child.parentElement = tab; };
    tab.getBoundingClientRect = () => ({ left: index * 67, right: index * 67 + 64, width: 64 });
    labels[index].getBoundingClientRect = tab.getBoundingClientRect;
  });
  const liveSurface = motionElement();
  const arrivingRow = element({ requestId: "42" });
  arrivingRow.classList.add("is-new");
  const panels = [
    motionElement({ panel: "live" }),
    motionElement({ panel: "statistics" }, true),
    motionElement({ panel: "config" }, true),
  ];
  for (const surface of [liveSurface, ...panels]) {
    surface.clientWidth = 1180;
    surface.querySelectorAll = () => [];
  }
  Object.defineProperty(liveSurface, "clientWidth", {
    get() { assert.fail("切回实时页时不应同步测量刚显示的请求表格"); },
  });
  panels[0].querySelector = (selector) => selector.includes(".c-console--live") ? liveSurface : null;
  const metric = motionElement();
  panels[1].clientWidth = 360;
  panels[1].querySelectorAll = (selector) => selector.includes(".c-metric") ? [metric] : [];
  panels[1].getAnimations = ({ subtree } = {}) => subtree
    ? panels[1].animations.concat(metric.animations)
    : panels[1].animations;
  const connectionSummary = motionElement({ action: "toggle-connections", connectionSummaryTrigger: "" });
  connectionSummary.closest = (selector) => selector === "[data-action]" ? connectionSummary : null;
  const connectionTrigger = element({ action: "toggle-connections" });
  const connectionPanel = motionElement({ connectionPanel: "" }, true);
  const connectionDock = element({ connectionDock: "" });
  const connectionSelectors = new Map([
    [".turbo-tab-indicator", indicator],
    [".turbo-panels", { clientWidth: 1180, querySelector: () => null }],
    ["[data-connection-summary-trigger]", connectionSummary],
    ["[data-connection-panel]", connectionPanel],
    ["[data-connection-dock]", connectionDock],
  ]);
  let onClick;
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) { if (type === "click") onClick = handler; },
    querySelector(selector) { return connectionSelectors.get(selector) ?? null; },
    querySelectorAll(selector) {
      if (selector === "[data-tab]") return tabs;
      if (selector === "[data-panel]") return panels;
      if (selector === ".c-request-row.is-new") return [arrivingRow];
      if (selector === '[data-action="toggle-connections"]') return [connectionSummary, connectionTrigger];
      return [];
    },
  };
  const window = {
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: false }),
    addEventListener() {},
    setInterval() {},
  };
  const clickTab = (tab) => onClick({
    target: { closest: (selector) => selector === "[data-tab]" ? tab : null },
  });

  await runApp(source, { document, window, URL, Intl });
  onClick({ target: connectionSummary });
  assert.equal(connectionSummary.attributes.get("aria-expanded"), "true");
  assert.equal(connectionTrigger.attributes.get("aria-expanded"), "true");

  clickTab(tabs[0]);
  assert.equal(arrivingRow.classList.contains("is-new"), true);
  clickTab(tabs[1]);
  assert.equal(arrivingRow.classList.contains("is-new"), false, "中断入场的请求行不应在切回时重播");
  assert.equal(indicator.parentElement, tabs[1]);
  assert.equal(indicator.animations[0].options.duration, 420);
  const frames = indicator.animations[0].keyframes;
  assert.equal(frames[0].transform, "translateX(-67px) scaleX(1)");
  assert.match(frames[1].transform, /scaleX\(1\.[0-9]+\)/);
  assert.equal(frames[2].transform, "translateX(0px) scaleX(1)");
  assert.equal(labels[1].animations[0].keyframes[0].backgroundPosition, "-67px 50%");
  clickTab(tabs[1]);
  assert.equal(indicator.animations.length, 1);
  assert.equal(connectionSummary.attributes.get("aria-expanded"), "true");
  assert.equal(connectionTrigger.attributes.get("aria-expanded"), "true");
  clickTab(tabs[2]);
  assert.equal(indicator.animations[0].cancelled, true);
  assert.ok(labels.every((label) => label.animations[0].cancelled));
  assert.equal(connectionSummary.attributes.get("aria-expanded"), "true");
  assert.equal(connectionTrigger.attributes.get("aria-expanded"), "true");
  clickTab(tabs[1]);

  assert.equal(panels[0].hidden, true);
  assert.equal(panels[1].hidden, false);
  assert.equal(panels[1].animations.length, 2);
  assert.match(panels[1].animations[0].keyframes[0].transform, /translate3d\(36px, 0, -64px\) rotateY\(5deg\)/);
  assert.equal(panels[1].animations[0].options.duration, 390);
  assert.equal(panels[1].animations[0].cancelled, true);
  assert.equal(metric.animations[0].cancelled, true);
  const metricShift = parseFloat(metric.animations[0].keyframes[0].translate);
  assert.ok(metricShift > 0 && metricShift <= 18, "窄屏指标卡进入位移应在统计页边距内");
  assert.match(panels[1].animations[1].keyframes[0].transform, /translate3d\(-36px, 0, -64px\) rotateY\(-5deg\)/);
  assert.equal(panels[1].animations[1].keyframes.at(-1).opacity, 1);

  clickTab(tabs[0]);
  assert.equal(connectionSummary.attributes.get("aria-expanded"), "true");
  assert.equal(connectionTrigger.attributes.get("aria-expanded"), "true");
  assert.equal(panels[0].animations.length, 0);
  assert.equal(liveSurface.animations.length, 1);
  assert.match(liveSurface.animations[0].keyframes[0].transform, /translate3d\(-76px, 0, -64px\) rotateY\(-5deg\)/);
});

test("减少动态效果时页面切换不播放动画", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const tabs = [element({ tab: "live" }), element({ tab: "statistics" })];
  const panels = [motionElement({ panel: "live" }), motionElement({ panel: "statistics" }, true)];
  let onClick;
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) { if (type === "click") onClick = handler; },
    querySelectorAll(selector) {
      if (selector === "[data-tab]") return tabs;
      if (selector === "[data-panel]") return panels;
      return [];
    },
  };
  const window = {
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: true }),
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, window, URL, Intl });
  onClick({ target: { closest: (selector) => selector === "[data-tab]" ? tabs[1] : null } });

  assert.equal(panels[1].hidden, false);
  assert.equal(panels[1].animations.length, 0);
});

test("条件区域从隐藏变为可见时播放轻量反馈", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const installUpdate = motionElement({ visible: "install-update" }, true);
  const document = {
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelectorAll(selector) {
      if (selector === "[data-visible]") return [installUpdate];
      return [];
    },
  };
  const window = {
    __TAURI__: { core: { invoke: async () => ({ updateState: "available" }) } },
    location: { href: "tauri://localhost/?tab=config" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: false }),
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(installUpdate.hidden, false);
  assert.equal(installUpdate.animations.length, 1);
  assert.equal(installUpdate.animations[0].options.duration, 140);
  assert.deepEqual(
    Array.from(installUpdate.animations[0].keyframes, (frame) => frame.opacity),
    [0, 1],
  );
});

test("最新版检查完成后显示已检查和 Turbo 已是最新", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  let onClick;
  const checkUpdate = element({ action: "check-for-updates" });
  checkUpdate.closest = (selector) => selector === "[data-action]" ? checkUpdate : null;
  const updateState = element({ state: "update-state" });
  const updateMessage = element({ state: "update-message" });
  const currentMark = element({ updateCurrentMark: "" });
  currentMark.hidden = true;
  const document = {
    hidden: false,
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) {
      if (type === "click") onClick = handler;
    },
    querySelector(selector) {
      return selector === "[data-update-current-mark]" ? currentMark : null;
    },
    querySelectorAll(selector) {
      if (selector === "[data-action]") return [checkUpdate];
      if (selector === "[data-state]") return [updateState, updateMessage];
      return [];
    },
  };
  const window = {
    __TAURI__: { core: { invoke(command) {
      if (command === "check_for_updates") {
        return Promise.resolve({ updateState: "current", updateMessage: "Turbo 已是最新", updateProgress: 100 });
      }
      return Promise.resolve({ updateState: "idle", updateMessage: "尚未检查更新", updateProgress: 0 });
    } } },
    location: { href: "tauri://localhost/?tab=config" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: false }),
    addEventListener() {},
    setInterval() {},
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));
  onClick({ target: checkUpdate });
  await new Promise((resolve) => setImmediate(resolve));

  assert.equal(updateState.textContent, "已检查");
  assert.equal(updateMessage.textContent, "Turbo 已是最新");
  assert.equal(currentMark.hidden, false);
  assert.equal(currentMark.classList.contains("is-entering"), true);
});

test("安装更新期间持续读取并展示下载进度", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  let status = {
    updateState: "available",
    updateMessage: "发现新版本 v0.1.0-pre.1",
    updateProgress: 0,
  };
  let statusPolls = 0;
  let onClick;
  let onTick;
  const installUpdate = element({ action: "install-update", visible: "install-update" });
  installUpdate.closest = (selector) => selector === "[data-action]" ? installUpdate : null;
  const updateState = element({ state: "update-state" });
  const updateMessage = element({ state: "update-message" });
  const updatePercent = motionElement({ state: "update-progress", visible: "update-progress" }, true);
  const progressTrack = motionElement({ visible: "update-progress" }, true);
  const progressFill = element({ stateProgress: "update-progress" });
  let progressScale = "";
  progressFill.style.setProperty = (name, value) => {
    if (name === "--progress") progressScale = value;
  };
  const document = {
    hidden: false,
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) {
      if (type === "click") onClick = handler;
    },
    querySelector() { return null; },
    querySelectorAll(selector) {
      if (selector === "[data-action]") return [installUpdate];
      if (selector === "[data-state]") return [updateState, updateMessage, updatePercent];
      if (selector === "[data-state-progress]") return [progressFill];
      if (selector === "[data-visible]") return [installUpdate, updatePercent, progressTrack];
      if (selector === '[role="progressbar"]') return [progressTrack];
      return [];
    },
  };
  const window = {
    __TAURI__: { core: { invoke(command) {
      if (command === "install_update") return new Promise(() => {});
      if (command === "get_app_status") {
        statusPolls += 1;
        return Promise.resolve(status);
      }
      return Promise.resolve({});
    } } },
    location: { href: "tauri://localhost/?tab=config" },
    history: { replaceState() {} },
    matchMedia: () => ({ matches: false }),
    addEventListener() {},
    setInterval(handler) { onTick = handler; },
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));
  onClick({ target: installUpdate });
  await new Promise((resolve) => setImmediate(resolve));

  status = {
    updateState: "downloading",
    updateMessage: "正在下载签名更新",
    updateProgress: 68,
  };
  await onTick();

  assert.equal(statusPolls, 2);
  assert.equal(updateState.textContent, "下载中");
  assert.equal(updateMessage.textContent, "正在下载签名更新");
  assert.equal(updatePercent.textContent, "68%");
  assert.equal(updatePercent.hidden, false);
  assert.equal(progressTrack.hidden, false);
  assert.equal(progressTrack.attributes.get("aria-valuenow"), "68");
  assert.equal(progressScale, "0.68");
  assert.equal(installUpdate.textContent, "更新中");
  assert.equal(installUpdate.disabled, true);
  assert.equal(installUpdate.attributes.get("aria-busy"), "true");
});

test("实时终端只增量追加新请求并同步触发传输脉冲", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  let status = {
    serviceHealthy: true,
    configState: "managed",
    recentRequests: [
      { id: 1, timestampMs: 1_000, status: 200, path: "/v1/responses", rawBytes: 100, sentBytes: 60, transport: "HTTP", result: "success" },
    ],
    trafficWindows: [],
  };
  let markup = "";
  let fullWrites = 0;
  const appends = [];
  const requestStream = element();
  Object.defineProperty(requestStream, "innerHTML", {
    get() { return markup; },
    set(value) { markup = value; fullWrites += 1; },
  });
  requestStream.insertAdjacentHTML = (_position, value) => {
    markup += value;
    appends.push(value);
  };
  let onAnimationEnd;
  const terminal = {
    scrollHeight: 100, scrollTop: 0, clientHeight: 100,
    addEventListener(type, handler) { if (type === "animationend") onAnimationEnd = handler; },
  };
  const selectors = new Map([
    ["[data-request-stream]", requestStream],
    [".c-terminal__window", terminal],
  ]);
  let onTick;
  const document = {
    hidden: false,
    readyState: "complete",
    body: element(),
    addEventListener() {},
    querySelector(selector) { return selectors.get(selector) ?? null; },
    querySelectorAll() { return []; },
  };
  const pulses = [];
  const window = {
    __TAURI__: { core: { invoke: async () => status } },
    TurboStrands: { setCount() {}, pulse(value) { pulses.push(value); } },
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval(handler) { onTick = handler; },
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));
  const writesAfterHydration = fullWrites;
  await onTick();

  assert.equal(fullWrites, writesAfterHydration);
  assert.equal(appends.length, 0);
  assert.equal(pulses.length, 0);

  status = {
    ...status,
    recentRequests: [
      ...status.recentRequests,
      { id: 2, timestampMs: 2_000, status: 200, path: "/v1/responses", rawBytes: 120, sentBytes: 60, transport: "WS", result: "success", model: "gpt-5.3-codex", threadId: "thread-123", sessionId: "session-123" },
    ],
  };
  await onTick();

  assert.equal(fullWrites, writesAfterHydration);
  assert.equal(appends.length, 1);
  assert.match(appends[0], /class="c-request-row is-new"/);
  assert.match(appends[0], /data-request-id="2"/);
  assert.match(appends[0], /<span class="c-transport__detail"[^>]*aria-describedby="request-detail-2"/);
  assert.match(appends[0], /<dt>模型<\/dt><dd>gpt-5\.3-codex<\/dd>/);
  assert.match(appends[0], /<dt>会话\/连接<\/dt><dd>— · —<\/dd>/);
  assert.equal(pulses.length, 1);
  assert.equal(pulses[0], 0.5);

  const row = element({ requestId: "2" });
  row.classList.add("is-new");
  onAnimationEnd({ target: row, animationName: "c-request-arrival" });
  assert.equal(row.classList.contains("is-new"), false, "请求高亮结束后释放动画标记");
});

test("相同状态轮询不改变实时终端的滚动位置", async () => {
  const live = await liveTailHarness();
  assert.equal(live.terminal.scrollTop, live.terminal.scrollHeight);

  live.scrollTo(176);
  await live.tick();
  assert.equal(live.terminal.scrollTop, 176);
  assert.equal(live.follow.hidden, true);

  live.scrollTo(175);
  await live.tick();
  assert.equal(live.terminal.scrollTop, 175);
  assert.equal(live.follow.hidden, false);
});

test("上滚后继续追加请求并提供回到最新操作", async () => {
  const live = await liveTailHarness();
  live.scrollTo(80);
  assert.equal(live.follow.hidden, false);
  assert.equal(live.followLabel.textContent, "回到最新");

  live.setRequests([
    { id: 1, timestampMs: 1_000, status: 200, path: "/v1/responses", rawBytes: 100, sentBytes: 60, transport: "HTTP", result: "success" },
    { id: 2, timestampMs: 2_000, status: 200, path: "/v1/responses", rawBytes: 120, sentBytes: 60, transport: "WS", result: "success" },
  ]);
  await live.tick();

  assert.equal(live.terminal.scrollTop, 80);
  assert.equal(live.followLabel.textContent, "1 条新请求");
  await live.click("follow-live");
  assert.equal(live.terminal.scrollTop, live.terminal.scrollHeight);
  assert.equal(live.follow.hidden, true);
  assert.equal(live.followLabel.textContent, "回到最新");
});

test("仅真实发布排空的空闲 1012 显示发布重建", async () => {
  const live = await liveTailHarness();
  live.setRequests([
    { id: 2, timestampMs: 2_000, status: 1012, path: "/v1/responses", rawBytes: 0, sentBytes: 0, transport: "WS", result: "error", route: "hybridWs", failurePhase: "hybridIdle", failureReason: "service restarting" },
    { id: 3, timestampMs: 3_000, status: 1012, path: "/v1/responses", rawBytes: 0, sentBytes: 0, transport: "WS", result: "error", route: "hybridWs", failurePhase: "hybridIdle", failureReason: "upstream requires HTTP replay" },
  ]);

  await live.tick();

  assert.equal(live.requestStream.innerHTML.match(/Hybrid WS.*发布重建/gu)?.length, 1);
  assert.equal(live.requestStream.innerHTML.match(/Hybrid WS.*连接恢复/gu)?.length, 1);
  assert.match(live.requestStream.innerHTML, /id="request-detail-2" role="tooltip"><strong>请求详情<\/strong>[\s\S]*<dt>异常<\/dt><dd>连接正在随版本发布重建，Turbo 会自动发起恢复连接，可以忽略此错误。<br>详细原因：service restarting<\/dd>/);
  assert.match(live.requestStream.innerHTML, /id="request-detail-3" role="tooltip"><strong>请求详情<\/strong>[\s\S]*<dt>异常<\/dt><dd>连接正在恢复。<br>详细原因：upstream requires HTTP replay<\/dd>/);
});

test("手动滚到底部或清空终端会恢复跟随", async () => {
  const live = await liveTailHarness();
  live.scrollTo(80);
  live.scrollTo(live.terminal.scrollHeight - live.terminal.clientHeight);
  assert.equal(live.follow.hidden, true);

  live.scrollTo(80);
  await live.click("clear-stream");
  assert.equal(live.follow.hidden, true);
  assert.equal(live.followLabel.textContent, "回到最新");
});

test("实时终端提供可访问的回到最新操作", async () => {
  const html = await readFile(new URL("../src/index.html", import.meta.url), "utf8");

  assert.match(html, /data-action="follow-live"[^>]*data-live-follow[^>]*hidden/);
  assert.match(html, /data-live-follow-label[^>]*aria-live="polite"[^>]*>回到最新</);
});

test("页面隐藏时暂停状态与连接摘要轮询并在恢复可见后立即刷新", async () => {
  const source = await readFile(new URL("../src/app.js", import.meta.url), "utf8");
  const invokes = [];
  let onTick;
  let onVisibilityChange;
  const document = {
    hidden: false,
    readyState: "complete",
    body: element(),
    addEventListener(type, handler) {
      if (type === "visibilitychange") onVisibilityChange = handler;
    },
    querySelectorAll() { return []; },
  };
  const window = {
    __TAURI__: { core: { invoke: async (command, args) => {
      invokes.push([command, args?.includeConnections]);
      return { connectionSnapshot: { currentConnections: 0 } };
    } } },
    location: { href: "tauri://localhost/?tab=live" },
    history: { replaceState() {} },
    addEventListener() {},
    setInterval(handler) { onTick = handler; return 1; },
    clearInterval(id) { assert.equal(id, 1); onTick = null; },
  };

  await runApp(source, { document, window, URL, Intl });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(invokes, [["get_app_status", true]]);
  assert.equal(typeof onTick, "function");

  document.hidden = true;
  onVisibilityChange();
  assert.equal(onTick, null);
  assert.deepEqual(invokes, [["get_app_status", true]]);

  document.hidden = false;
  onVisibilityChange();
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(invokes, [["get_app_status", true], ["get_app_status", true]]);
  assert.equal(typeof onTick, "function");
});

test("跨搜索导入只保存勾选的新模型，并遵守当前模型的上下文上限", async () => {
  const harness = await catalogHarness({
    discoveredModels: ["alpha", "gamma", "delta", "epsilon"].map((slug) => ({ slug })),
    codexContextLimits: { gamma: 128000 },
  });
  await harness.click("discover-models");
  assert.doesNotMatch(harness.discoveryList().innerHTML, /data-model-choice="alpha"/);
  await harness.inputDiscoveryFilter("GAMMA");
  harness.selectDiscovered("gamma");
  await harness.inputDiscoveryFilter("delta");
  harness.selectDiscovered("delta");
  await harness.click("import-all-models");
  const saves = harness.calls.filter((call) => call.command === "save_model_settings");
  assert.equal(saves.length, 1);
  const saved = JSON.parse(JSON.stringify(saves[0].args));
  assert.deepEqual(saved.policy, { defaultTransport: "auto", models: {} });
  assert.deepEqual(saved.models.map(({ slug }) => slug), ["alpha", "gamma", "delta"]);
  assert.equal(saved.models[1].contextWindow, 128000);
  assert.equal(saved.models[2].contextWindow, 275000);
});

test("上游发现列表支持本地筛选并按手动创建默认参数初始化模型能力", async () => {
  const discoveredModels = [
    { slug: "deepseek-chat", displayName: "DeepSeek Chat" },
    { slug: "gpt-5-preview", displayName: "GPT 5 Preview" },
    { slug: "grok-4.6", displayName: "grok-4.6", inputModalities: ["text"] },
  ];
  const harness = await catalogHarness({ discoveredModels });
  await harness.click("discover-models");

  // 默认显示全部发现的模型
  assert.match(harness.discoveryList().innerHTML, /deepseek-chat/);
  assert.match(harness.discoveryList().innerHTML, /gpt-5-preview/);
  assert.match(harness.discoverySummary().textContent, /3 个模型/);

  // 输入筛选关键词进行本地过滤
  await harness.inputDiscoveryFilter("deepseek");
  assert.match(harness.discoveryList().innerHTML, /deepseek-chat/);
  assert.doesNotMatch(harness.discoveryList().innerHTML, /gpt-5-preview/);
  assert.match(harness.discoverySummary().textContent, /匹配 1 \/ 3 个模型/);

  // 筛选无匹配项
  await harness.inputDiscoveryFilter("not-found-model");
  assert.match(harness.discoveryList().innerHTML, /未找到匹配的模型/);

  // 恢复筛选
  await harness.inputDiscoveryFilter("");
  assert.match(harness.discoveryList().innerHTML, /deepseek-chat/);
  assert.match(harness.discoveryList().innerHTML, /gpt-5-preview/);

  // 导入未填上下文和思考强度的模型，检查是否按手动创建默认参数初始化
  await harness.importDiscovered("deepseek-chat");
  const save = harness.calls.find((call) => call.command === "save_model_settings");
  assert.ok(save, "save_model_settings was called on import");
  const importedModel = save.args.models.find((model) => model.slug === "deepseek-chat");
  assert.ok(importedModel, "imported deepseek-chat exists in saved models");
  assert.equal(importedModel.contextWindow, 275000);
  assert.equal(importedModel.maxContextWindow, 275000);
  assert.equal(importedModel.autoCompactTokenLimit, 247500);
  assert.equal(JSON.stringify(importedModel.supportedReasoningLevels), JSON.stringify([
    { effort: "low", description: "" },
    { effort: "medium", description: "" },
    { effort: "high", description: "" },
    { effort: "xhigh", description: "" },
  ]));
  assert.equal(importedModel.defaultReasoningLevel, "high");
  assert.equal(JSON.stringify(importedModel.inputModalities), JSON.stringify(["text", "image"]));
  assert.equal(importedModel.fieldSources.contextWindow, "模板");
  assert.equal(importedModel.fieldSources.maxContextWindow, "模板");
  assert.equal(importedModel.fieldSources.supportedReasoningLevels, "模板");
  assert.equal(importedModel.fieldSources.defaultReasoningLevel, "模板");
  assert.equal(importedModel.fieldSources.inputModalities, "模板");

  await harness.click("discover-models");
  assert.doesNotMatch(harness.discoveryList().innerHTML, /data-model-import="deepseek-chat"/);
  await harness.importDiscovered("grok-4.6");
  const grokSave = harness.calls.filter((call) => call.command === "save_model_settings").at(-1);
  assert.ok(grokSave, "save_model_settings was called on grok import");
  const grok = grokSave.args.models.find((model) => model.slug === "grok-4.6");
  assert.equal(JSON.stringify(grok.inputModalities), JSON.stringify(["text", "image"]));
  assert.equal(grok.fieldSources.inputModalities, "模板");
});
