(() => {
  "use strict";

  const TABS = ["live", "statistics", "config"];
  const RANGE_LABELS = { 1: "最近 1 分钟", 10: "最近 10 分钟", 60: "最近 1 小时", 1440: "最近 1 天" };
  const REQUEST_ROUTE_LABELS = {
    hybridWs: "Hybrid WS",
    hybridColdStartHttp: "首轮 HTTP",
    hybridRecoveryHttp: "回退 HTTP",
    hybridPolicyHttp: "压缩 HTTP",
    hybridCapabilityHttp: "压缩 HTTP",
    hybridLargeRequestHttp: "大请求 HTTP",
    directHttp: "压缩 HTTP",
  };
  const ROLLING_WINDOWS = [1, 10, 60, 1440];
  const RECENT_CLOSED_LIMIT = 8;
  const CONNECTION_DENSITIES = ["full", "compact", "state-only"];
  const CONNECTION_DRAG_THRESHOLD_PX = 36;
  const LIVE_TAIL_THRESHOLD_PX = 24;
  const AI_COVE_URL = "https://ai-cove.com";
  const AI_COVE_UPSTREAM = "https://api.ai-cove.com/v1";
  const UPSTREAM_TRIPLE_CLICK_WINDOW_MS = 600;
  const HTTP_DEGRADATION_WINDOW_MS = 5 * 60_000;
  const HTTP_DEGRADATION_MIN_SPAN_MS = 30_000;
  const HTTP_DEGRADATION_MIN_REQUESTS = 5;
  const MODEL_CONTEXT_MIN = 125_000;
  const MODEL_CONTEXT_DEFAULT = 275_000;
  const MODEL_REASONING_OPTIONS = ["low", "medium", "high", "xhigh", "max", "ultra"];
  const DEFAULT_MODEL_CAPABILITIES = Object.freeze({
    inputModalities: ["text", "image"],
    supportsSearchTool: false,
    supportsParallelToolCalls: false,
    supportsImageDetailOriginal: false,
    toolMode: null,
    experimentalSupportedTools: [],
    serviceTiers: [],
    defaultServiceTier: null,
    useResponsesLite: false,
    preferWebsockets: false,
  });
  const NETWORK_ERROR_MESSAGE = "请求未能连接到 AI Cove 上游，疑似当前网络或代理异常。\n请尝试切换手机热点排查，如果无法定位请联管理员。";
  const NETWORK_FAILURE_STAGE_LABELS = Object.freeze({
    dns: "DNS 解析",
    tls: "TLS 握手",
    connect: "TCP 建连",
    write: "请求写入",
    read: "响应读取",
    timeout: "请求超时",
    reset: "连接重置",
    upstreamHttp: "上游 HTTP",
    unknown: "未知网络阶段",
  });
  const IMAGE_RESULT_LABELS = { policy: "按策略保留", threshold: "低于阈值", preserve: "保留原图", notSmaller: "原图更小", lossless: "无损", lossy: "有损", resized: "已缩放" };
  const REQUEST_FAILURE_LABELS = Object.freeze({
    499: "请求已取消",
    401: "认证失败",
    403: "认证失败",
    404: "地址不存在",
    408: "请求超时",
    413: "内容过大",
    429: "请求过于频繁",
    500: "服务不可用",
    503: "服务不可用",
    504: "请求超时",
  });
  const invoke = window.__TAURI__?.core?.invoke;
  const telemetry = window.TurboTelemetry;
  const connectionDom = window.TurboConnectionDOM;
  const numberFormatter = new Intl.NumberFormat("zh-CN");
  const motion = { pageMs: 180, revealMs: 140, shiftPx: 10, blurPx: 3, easing: "cubic-bezier(0.16, 1, 0.3, 1)" };
  const UPDATE_PREFERENCE_KEY = "ai-cove-turbo.update-check.v1";
  const $ = (selector) => document.querySelector?.(selector) ?? null;
  const all = (selector) => document.querySelectorAll?.(selector) ?? [];

  const desktopStatus = {
    serviceHealthy: false,
    endpoint: "—",
    configState: "starting",
    configMessage: "正在读取 Turbo 状态",
    technicalDetail: "",
    provider: "—",
    upstream: "—",
    originalUpstream: "—",
    aiCoveUpstream: true,
    aiCoveUpstreamFixAvailable: false,
    compressionEnabled: true,
    compressionVerified: false,
    websocketEnabled: true,
    websocketVerified: false,
    websocketZstdVerified: false,
    websocketState: "waiting",
    prewarmState: "disabled",
    modelPolicy: { defaultTransport: "auto", models: {}, reason: null },
    // Fast 暂停：平台再次需要时恢复模型候选的开关与状态同步。
    // fastModels: [],
    transportCapabilityReason: null,
    websocketHandshakes: 0,
    websocketMessages: 0,
    websocketRawBytes: 0,
    websocketSentBytes: 0,
    httpFallbacks: 0,
    hybridWs: 0,
    hybridColdStartHttp: 0,
    hybridRecoveryHttp: 0,
    hybridPolicyHttp: 0,
    hybridCapabilityHttp: 0,
    directHttp: 0,
    autostartEnabled: true,
    dockVisible: true,
    dockControlAvailable: true,
    codexState: "checking",
    restartRequired: false,
    desktopRestarted: false,
    requests: 0,
    rawBytes: 0,
    sentBytes: 0,
    compressionRatio: 0,
    recentRequests: [],
    sessionNames: {},
    trafficWindows: [],
    updateState: "idle",
    updateMessage: "尚未检查更新",
    updateProgress: 0,
    catalog: { path: "~/.codex/model-catalogs/ai_cove_turbo.json", state: "starting", sourcePath: null, models: [], changes: [], restartRequired: false, loaded: false, requestVerified: false, revision: "" },
  };

  function buildPreviewTelemetry() {
    const now = Date.now();
    const samples = [
      { id: 1, ageSeconds: 3, status: 200, path: "/v1/responses", rawBytes: 186_420, sentBytes: 82_110, transport: "WS", result: "success", route: "hybridWs", model: "gpt-5.3-codex", threadId: "thread-7c2a91df", connectionId: "S002", sessionName: "代码审查", firstFrameMs: 120, firstTokenMs: 420, durationMs: 1_800 },
      { id: 2, ageSeconds: 11, status: 200, path: "/v1/responses", rawBytes: 94_280, sentBytes: 51_360, transport: "HTTP", result: "success", route: "hybridColdStartHttp", model: "gpt-5.4", sessionId: "会话 02", sessionName: "—", durationMs: 2_400 },
      { id: 3, ageSeconds: 48, status: 201, path: "/v1/files", rawBytes: 128_610, sentBytes: 67_240, transport: "HTTP", result: "success", route: "directHttp", model: "—", sessionId: "—", connectionId: "—", sessionName: "—", durationMs: 310 },
      { id: 4, ageSeconds: 210, status: 200, path: "/v1/responses", rawBytes: 121_000, sentBytes: 116_000, transport: "HTTP", result: "fallback", route: "hybridRecoveryHttp", model: "gpt-5.3-codex", threadId: "thread-7c2a91df", connectionId: "S003", sessionName: "代码审查", durationMs: 3_100 },
      { id: 5, ageSeconds: 1_080, status: 200, path: "/v1/responses", rawBytes: 212_000, sentBytes: 104_000, transport: "WS", result: "success", route: "hybridWs" },
      { id: 6, ageSeconds: 10_800, status: 200, path: "/v1/responses", rawBytes: 246_000, sentBytes: 119_000, transport: "HTTP", result: "success" },
      { id: 7, ageSeconds: 43_200, status: 200, path: "/v1/responses", rawBytes: 152_000, sentBytes: 143_000, transport: "HTTP", result: "fallback" },
      { id: 8, ageSeconds: 82_800, status: 200, path: "/v1/responses", rawBytes: 178_000, sentBytes: 82_000, transport: "WS", result: "success" },
    ].map((sample) => ({ ...sample, timestampMs: now - sample.ageSeconds * 1_000 }));
    const specs = [[1, 10, 6], [10, 60, 10], [60, 300, 12], [1440, 3_600, 24]];
    const trafficWindows = specs.map(([minutes, bucketSeconds, bucketCount]) => {
      const bucketMs = bucketSeconds * 1_000;
      const currentPeriodStartMs = now - now % bucketMs;
      const rangeStart = currentPeriodStartMs - (bucketCount - 1) * bucketMs;
      const buckets = Array.from({ length: bucketCount }, (_, index) => ({
        startMs: rangeStart + index * bucketMs,
        endMs: rangeStart + (index + 1) * bucketMs,
        series: [],
      }));
      samples.forEach((sample) => {
        const index = Math.floor((sample.timestampMs - rangeStart) / bucketMs);
        if (index < 0 || index >= buckets.length) return;
        const key = `${sample.transport}:${sample.result}`;
        let series = buckets[index].series.find((item) => item.key === key);
        if (!series) {
          series = { key, transport: sample.transport, result: sample.result, requests: 0, rawBytes: 0, sentBytes: 0 };
          buckets[index].series.push(series);
        }
        series.requests += 1;
        series.rawBytes += sample.rawBytes;
        series.sentBytes += sample.sentBytes;
      });
      buckets.forEach((bucket) => bucket.series.forEach((series) => delete series.key));
      return { minutes, bucketSeconds, currentPeriodStartMs, buckets };
    });
    return { recentRequests: samples.slice(0, 5).reverse(), trafficWindows };
  }

  const previewTelemetry = buildPreviewTelemetry();
  const previewStatus = {
    ...desktopStatus,
    ...previewTelemetry,
    serviceHealthy: true,
    endpoint: "http://127.0.0.1:44175/v1",
    configState: "managed",
    configMessage: "Preview：配置已生效",
    codexState: "active",
    provider: "ai-cove",
    upstream: "https://api.ai-cove.com/v1",
    originalUpstream: "https://api.ai-cove.com/v1",
    compressionVerified: true,
    websocketVerified: true,
    websocketZstdVerified: true,
    websocketState: "connected",
    websocketHandshakes: 8,
    websocketMessages: 12,
    httpFallbacks: 2,
    hybridWs: 9,
    hybridColdStartHttp: 1,
    hybridRecoveryHttp: 2,
    hybridCapabilityHttp: 1,
    directHttp: 3,
    requests: 24,
    rawBytes: 1_840_000,
    sentBytes: 1_060_000,
    compressionRatio: 42.4,
    updateState: "available",
    updateMessage: "Preview：发现可安装的新版本",
    modelPolicy: { defaultTransport: "auto", models: { "ox-alpha": "http" }, reason: null },
    transportCapabilities: {
      "gpt-5.3-codex": { transport: "websocket", reasonCode: "ok" },
      "gpt-5.4": { transport: "websocket", reasonCode: "ok" },
      "ox-alpha": { transport: "http", reasonCode: "no_responses_websocket_channel" },
      "grok-4.6": { transport: "websocket", reasonCode: "ok" },
      "codex-auto-review": { transport: "websocket", reasonCode: "ok" },
    },
    catalog: {
      path: "~/.codex/model-catalogs/ai_cove_turbo.json",
      state: "owned",
      sourcePath: "~/.codex/model-catalogs/gpt-5.6-1m.json",
      models: [
        { slug: "gpt-5.3-codex", displayName: "GPT-5.3 Codex", description: "默认的 Codex 主力候选", visibility: "list", priority: 1, contextWindow: 272000, maxContextWindow: 872000, supportedReasoningLevels: [{ effort: "low", description: "低延迟" }, { effort: "high", description: "深度推理" }], defaultReasoningLevel: "low", supportsReasoningSummaryParameter: true, defaultReasoningSummary: "auto", inputModalities: ["text", "image"], fieldSources: { contextWindow: "上游", maxContextWindow: "上游", supportedReasoningLevels: "上游" } },
        { slug: "gpt-5.4", rootMissing: true, displayName: "GPT-5.4", description: "适合复杂分析与长上下文", visibility: "list", priority: 2, contextWindow: 272000, maxContextWindow: 872000, supportedReasoningLevels: [{ effort: "medium", description: "平衡" }, { effort: "high", description: "深度推理" }], defaultReasoningLevel: "medium", supportsReasoningSummaryParameter: true, defaultReasoningSummary: "auto", inputModalities: ["text", "image"], fieldSources: { contextWindow: "上游", maxContextWindow: "上游", supportedReasoningLevels: "上游" } },
        { slug: "ox-alpha", displayName: "ox-alpha", description: "上游不提供 WebSocket", visibility: "list", priority: 3, contextWindow: 125000, maxContextWindow: 250000, supportedReasoningLevels: [{ effort: "none", description: "不使用推理" }], defaultReasoningLevel: "none", inputModalities: ["text"], fieldSources: { contextWindow: "上游", maxContextWindow: "上游", supportedReasoningLevels: "上游" } },
        { slug: "grok-4.6", displayName: "grok-4.6", description: "备用创意与检索候选", visibility: "hide", priority: 4, contextWindow: 128000, maxContextWindow: 256000, supportedReasoningLevels: [{ effort: "medium", description: "平衡" }], defaultReasoningLevel: "medium", inputModalities: ["text"], fieldSources: { contextWindow: "上游", maxContextWindow: "上游", supportedReasoningLevels: "上游" } },
        { slug: "codex-auto-review", displayName: "codex-auto-review", description: "用于代码审查的低频候选", visibility: "hide", priority: 5, contextWindow: 125000, maxContextWindow: 250000, supportedReasoningLevels: [{ effort: "high", description: "深度推理" }], defaultReasoningLevel: "high", inputModalities: ["text"], fieldSources: { contextWindow: "上游", maxContextWindow: "上游", supportedReasoningLevels: "上游" } },
      ],
      changes: [],
      restartRequired: false,
      loaded: true,
      requestVerified: false,
      revision: "preview-revision",
      metadata: { rootAvailable: true, rootSourceType: "bundled_cli", rootRemovedSlugs: ["gpt-5.4", "gpt-5.4-mini"] },
    },
  };
  const previewConnectionSnapshot = {
    currentConnections: 6,
    prewarm: 4,
    boundThreads: [
      { id: "S001", threadId: "thread-7c2a91df", activity: "down", idleSeconds: 0, reclaimPolicy: "threadEnd" },
      { id: "S002", threadId: "thread-7c2a91df", activity: "idle", idleSeconds: 18, reclaimPolicy: "threadEnd" },
    ],
    transitions: [{ id: "S003", threadId: "thread-7c2a91df", connectionId: "S003", label: "恢复绑定连接", stage: "等待可用连接", detail: "上游连接关闭", elapsedSeconds: 2 }],
    recentClosed: [
      { id: "C001", threadId: "thread-7c2a91df", connectionId: "S003", reason: "上游连接关闭", agoSeconds: 12, normal: false },
    ],
  };
  let state = { ...(invoke ? desktopStatus : previewStatus), tab: "live", configView: "settings", nonAiCoveConfirmed: false };
  let pendingAction = "";
  let refreshing = false;
  let statusTimer = null;
  let capabilityRefreshPending = false;
  let capabilityUnlisten = null;
  let capabilityListenerClosed = false;
  let streamPaused = false;
  let liveTailFollowing = true;
  let unseenLiveRequests = 0;
  let liveStreamChanged = true;
  let clearedThroughId = 0;
  let displayedRequests = [];
  let renderedRequestIds = [];
  let liveStreamHydrated = false;
  let statusHydrated = !invoke;
  let renderedBarMarkup = "";
  let activeChartIndex = 0;
  let connectionPanelOpen = false;
  let connectionPanelTrigger = null;
  let connectionDockOffset = 0;
  let aiCoveBubbleOpen = false;
  let upstreamClickTimes = [];
  let upstreamDialogTrigger = null;
  let renderedUpstreamCandidateMarkup = "";
  let routeResetOpen = false;
  let routeResetTrigger = null;
  let updateBubbleOpen = !invoke;
  let updateCheckInFlight = false;
  let renderedUpdateState = null;
  let updatePreference = readUpdatePreference();
  let connectionSnapshot = invoke
    ? { currentConnections: 0, prewarm: 0, boundThreads: [], transitions: [], recentClosed: [] }
    : previewConnectionSnapshot;
  let connectionLoading = false;
  let connectionHydrated = !invoke;
  let connectionError = "";
  const sessionNumbers = new Map();
  const connectionNumbers = new Map();
  const sessionInfos = new Map();
  const closedSessionLayouts = new Map();

  const actions = {
    "toggle-compression": ["set_compression", () => ({ enabled: !state.compressionEnabled })],
    "toggle-websocket": ["set_websocket", () => ({ enabled: !state.websocketEnabled })],
    "toggle-autostart": ["set_autostart", () => ({ enabled: !state.autostartEnabled })],
    "toggle-dock": ["set_dock_visible", () => ({ visible: !state.dockVisible })],
    "restart-codex": ["restart_codex"],
    "retry-takeover": ["retry_takeover"],
    "set-ai-cove-upstream": ["set_ai_cove_upstream"],
    "confirm-non-ai-cove": ["confirm_non_ai_cove"],
    "reset-route-metrics": ["reset_route_metrics"],
    "check-for-updates": ["check_for_updates"],
    "install-update": ["install_update"],
  };
  let catalogDraft = null;
  let modelPolicyDraft = null;
  let renderedModelCatalogMarkup = "";
  let modelCatalogActionMessage = "";
  let catalogRepairError = "";
  let catalogMutationVersion = 0;
  // let fastModelUpdateVersion = 0;
  let pendingDeleteSlug = "";
  let modelDeleteTrigger = null;
  let draggedCatalogSlug = "";
  let draggedCatalogTargetSlug = "";
  let catalogPointerDrag = null;
  let discoveredModels = [];
  let discoveryQuery = "";
  let editorDraft = null;
  let editorMode = "create";
  let editorOriginal = null;
  let editorTouchedFields = new Set();
  let editorCappedAt = null;
  let editorDraftKey = "";

  function readTab() {
    const requestedTab = new URL(window.location.href).searchParams.get("tab");
    if (TABS.includes(requestedTab)) return requestedTab;
    if (requestedTab === "runtime") return "live";
    if (requestedTab === "stats") return "statistics";
    return "live";
  }

  const CONFIG_VIEWS = ["settings", "catalog", "skills"];

  function readConfigView() {
    const requestedView = new URL(window.location.href).searchParams.get("view");
    return CONFIG_VIEWS.includes(requestedView) ? requestedView : "settings";
  }

  function syncSkillsActivation() {
    const active = state.tab === "config" && !document.hidden;
    window.TurboSkills?.activate?.(active);
  }

  function updateUrl() {
    const url = new URL(window.location.href);
    url.searchParams.delete("variant");
    url.searchParams.set("tab", state.tab);
    url.searchParams.set("view", state.configView);
    window.history.replaceState({}, "", url);
  }

  function updateDayKey() {
    const now = new Date();
    return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  }

  function readUpdatePreference() {
    if (!invoke) return {};
    try {
      const value = JSON.parse(window.localStorage?.getItem(UPDATE_PREFERENCE_KEY) || "{}");
      return value && typeof value === "object" ? { dismissedDay: value.dismissedDay } : {};
    } catch {
      return {};
    }
  }

  function writeUpdatePreference(next) {
    updatePreference = next;
    if (!invoke) return;
    try {
      // Only dismissal survives a restart; update results belong to the running binary.
      window.localStorage?.setItem(UPDATE_PREFERENCE_KEY, JSON.stringify({ dismissedDay: next.dismissedDay }));
    } catch {
      // Ignore unavailable webview storage; the current session still works.
    }
  }

  function renderUpdateBubble() {
    const slot = $("[data-update-bubble-slot]");
    const bubble = $("[data-update-bubble]");
    if (!slot || !bubble) return;
    const updateState = String(state.updateState).toLowerCase();
    const available = ["available", "downloaded"].includes(updateState);
    const visible = updateBubbleOpen && available && pendingAction !== "install-update";
    slot.hidden = !visible;
    [$("[data-action='install-update-bubble']"), $("[data-action='ignore-update-bubble']")].forEach((control) => {
      if (control) control.disabled = Boolean(pendingAction) || !available;
    });
    if (!visible) return;
    const message = $("[data-update-bubble-message]");
    const cleanMessage = String(state.updateMessage || "发现可安装的新版本").replace(/^Preview：/, "");
    if (message) message.textContent = cleanMessage;
  }

  function setUpdateBubbleOpen(open) {
    updateBubbleOpen = Boolean(open);
    renderUpdateBubble();
  }

  function setRouteResetOpen(open, { restoreFocus = false, trigger = null } = {}) {
    routeResetOpen = Boolean(open);
    routeResetTrigger = trigger || routeResetTrigger || $("[data-action='reset-route-metrics']");
    const bubble = $("[data-route-reset-popover]");
    if (bubble) bubble.hidden = !routeResetOpen;
    routeResetTrigger?.setAttribute("aria-expanded", String(routeResetOpen));
    if (routeResetOpen) {
      if (bubble && !bubble.dataset.portaled) {
        document.body.appendChild(bubble);
        bubble.dataset.portaled = "true";
      }
      positionRouteResetPopover();
      $("[data-action='confirm-route-reset']")?.focus?.();
    }
    else if (restoreFocus) routeResetTrigger?.focus?.();
  }

  function positionRouteResetPopover(trigger = routeResetTrigger, bubble = $("[data-route-reset-popover]")) {
    if (!trigger || !bubble) return;
    const triggerRect = trigger.getBoundingClientRect();
    const bubbleRect = bubble.getBoundingClientRect();
    const gap = 8;
    const viewportWidth = window.innerWidth || document.documentElement?.clientWidth || 320;
    const viewportHeight = window.innerHeight || document.documentElement?.clientHeight || 240;
    const spaceAbove = triggerRect.top - gap;
    const spaceBelow = viewportHeight - triggerRect.bottom - gap;
    const placeAbove = spaceAbove >= bubbleRect.height || spaceAbove >= spaceBelow;
    const maxTop = Math.max(gap, viewportHeight - bubbleRect.height - gap);
    const preferredTop = (placeAbove ? triggerRect.top - bubbleRect.height - gap : triggerRect.bottom + gap) - 10;
    const maxLeft = Math.max(gap, viewportWidth - bubbleRect.width - gap);
    const left = Math.min(Math.max(gap, triggerRect.right - bubbleRect.width), maxLeft);
    bubble.style.setProperty("--route-reset-popover-top", `${Math.min(Math.max(gap, preferredTop), maxTop)}px`);
    bubble.style.setProperty("--route-reset-popover-left", `${left}px`);
    bubble.dataset.placement = placeAbove ? "above" : "below";
  }

  function setModelDeleteOpen(slug, trigger = null, { restoreFocus = false } = {}) {
    const previousTrigger = modelDeleteTrigger;
    pendingDeleteSlug = String(slug || "");
    modelDeleteTrigger = trigger || (pendingDeleteSlug ? previousTrigger : null);
    const bubble = $("[data-model-delete-popover]");
    if (!bubble) return;
    if (!pendingDeleteSlug) {
      bubble.hidden = true;
      modelDeleteTrigger = null;
      if (restoreFocus) previousTrigger?.focus?.();
      return;
    }
    const model = catalogModels().find((candidate) => candidate.slug === pendingDeleteSlug);
    const modelLabel = model?.displayName || pendingDeleteSlug;
    const title = bubble.querySelector("[data-model-delete-title]");
    const message = bubble.querySelector("[data-model-delete-message]");
    if (title) title.textContent = `确认删除「${modelLabel}」？`;
    if (message) message.textContent = "删除后可从上游重新导入。";
    if (!bubble.dataset.portaled) {
      document.body.appendChild(bubble);
      bubble.dataset.portaled = "true";
    }
    bubble.hidden = false;
    positionRouteResetPopover(modelDeleteTrigger, bubble);
    $("[data-action='confirm-model-delete']")?.focus?.();
  }

  function closeModelDeletePopover({ restoreFocus = false } = {}) {
    setModelDeleteOpen("", null, { restoreFocus });
  }

  function markUpdateCheckedToday() {
    if (!invoke) return;
    writeUpdatePreference({ ...updatePreference, checkedDay: updateDayKey() });
  }

  async function checkUpdatesOncePerDay() {
    if (!invoke || updateCheckInFlight || document.hidden || document.visibilityState !== "visible") return;
    const today = updateDayKey();
    if (updatePreference.checkedDay === today) return;
    markUpdateCheckedToday();
    updateCheckInFlight = true;
    // const fastVersion = fastModelUpdateVersion;
    try {
      applyStatus(await invoke("check_for_updates") /*, { fastVersion } */);
    } catch (error) {
      state.updateState = "error";
      state.updateMessage = "检查更新失败，可稍后重试";
      state.technicalDetail = error instanceof Error ? error.message : String(error);
      renderState();
    } finally {
      updateCheckInFlight = false;
    }
  }

  function setAiCoveBubbleOpen(open, { restoreFocus = false } = {}) {
    const trigger = $("[data-ai-cove-trigger]");
    const bubble = $("[data-ai-cove-bubble]");
    aiCoveBubbleOpen = Boolean(open);
    trigger?.setAttribute("aria-expanded", String(aiCoveBubbleOpen));
    if (bubble) bubble.hidden = !aiCoveBubbleOpen;
    if (!aiCoveBubbleOpen && restoreFocus) trigger?.focus?.();
  }

  function formatConfigState() {
    const labels = {
      active: "已生效",
      healthy: "已生效",
      managed: "已生效",
      starting: "检查中",
      warning: "等待确认",
      blocked: "已阻塞",
      conflict: "配置冲突",
      needs_https: "需要改为 HTTPS",
      restored: "已恢复原配置",
      error: "发生错误",
      missing: "未找到配置",
    };
    return labels[String(state.configState).toLowerCase()] ?? state.configState ?? "未知";
  }

  function configReady() {
    return ["active", "healthy", "managed"].includes(String(state.configState).toLowerCase());
  }

  function formatVerification() {
    if (!state.compressionEnabled) return "已关闭";
    return state.compressionVerified ? "压缩已验证（zstd）" : "等待真实请求验证";
  }

  function formatWebsocketStatus() {
    if (!state.websocketEnabled) return "已关闭";
    const labels = {
      connected: "连接已验证",
      closed: "已验证 · 当前已关闭",
      failed: "连接失败 · 已回退 HTTP",
      conflict: "配置被外部修改",
      waiting: "等待首次连接验证",
    };
    return labels[String(state.websocketState).toLowerCase()] ?? "等待首次连接验证";
  }

  function formatUpdateState() {
    const labels = {
      idle: "尚未检查",
      checking: "检查中",
      current: "已检查",
      available: "发现新版本",
      downloaded: "可安装",
      downloading: "下载中",
      installing: "安装中",
      ready: "安装完成",
      unconfigured: "未配置",
      error: "更新失败",
    };
    return labels[String(state.updateState).toLowerCase()] ?? state.updateState ?? "未知";
  }

  function renderUpdateCurrentMark() {
    const mark = $("[data-update-current-mark]");
    if (!mark) return;
    const updateState = String(state.updateState).toLowerCase();
    const isCurrent = updateState === "current";
    const enteredCurrent = isCurrent && renderedUpdateState !== "current";
    mark.hidden = !isCurrent;
    if (!isCurrent) {
      mark.classList.remove("is-entering");
    } else if (enteredCurrent) {
      mark.classList.remove("is-entering");
      void mark.offsetWidth;
      mark.classList.add("is-entering");
    }
    renderedUpdateState = updateState;
  }

  function modelCapabilityUnavailable(capability) {
    return capability?.allowed === false || capability?.reasonCode === "model_not_allowed";
  }

  function noUpstreamWebsocketModels() {
    const { catalog, transportCapabilities } = state;
    if (!state.websocketEnabled || !state.serviceHealthy || !configReady() || catalog?.state !== "owned") return false;
    const candidates = catalog.models.map(({ slug }) => transportCapabilities?.[slug])
      .filter((capability) => !modelCapabilityUnavailable(capability));
    return candidates.length > 0 && candidates.every((capability) =>
      capability?.allowed === true && capability.transport === "http"
      && (capability.reasonCode === "no_responses_websocket_channel"
        || capability.reasonCode === "responses_websocket_unavailable"));
  }

  function activationSummary(noWebsocketModels) {
    if (String(state.configState).toLowerCase() === "needs_https") return "请先将上游改为 HTTPS";
    if (!state.serviceHealthy) return "本地通道尚未就绪";
    if (!configReady()) return "等待 Turbo 完成配置";
    const codex = String(state.codexState).toLowerCase();
    const pending = {
      checking: "正在检查 Codex 状态",
      restart_required: "需要重启 Codex 才会生效",
      waiting_start: "等待启动 Codex",
      restarting: "正在重启 Codex",
      waiting_request: "Codex 已启动，等待真实请求验证",
      restart_failed: "Codex 重启失败，可重试",
    };
    if (pending[codex]) return pending[codex];
    const httpReady = !state.compressionEnabled || state.compressionVerified;
    if (httpReady && noWebsocketModels) return "HTTP 已生效";
    const websocketReady = !state.websocketEnabled || (state.websocketVerified && state.websocketZstdVerified);
    if (httpReady && websocketReady) return "HTTP / WebSocket 均已生效";
    return "通道可用，等待真实请求验证";
  }

  function totalRequests() {
    return (Number(state.requests) || 0) + (Number(state.websocketMessages) || 0);
  }

  function runtimeObserved() {
    return totalRequests() > 0 || Number(state.websocketHandshakes) > 0;
  }

  function isNetworkIssue(request) {
    return request?.path === "/v1/responses"
      && request?.route === "directHttp"
      && request?.result === "error"
      && Number(request?.status) === 502;
  }

  function requestFailureLabel(request) {
    if (isNetworkIssue(request)) return "网络异常";
    return REQUEST_FAILURE_LABELS[Number(request?.status)] ?? "请求失败";
  }

  function requestFailureDetail(request, { releaseRebuild = false, recovering = false } = {}) {
    if (isNetworkIssue(request)) {
      const stage = NETWORK_FAILURE_STAGE_LABELS[String(request?.failureStage ?? "").trim()];
      return stage ? `${NETWORK_ERROR_MESSAGE}\n诊断阶段：${stage}` : NETWORK_ERROR_MESSAGE;
    }
    const reason = String(request?.failureReason ?? "").trim();
    if (recovering) {
      const prefix = releaseRebuild
        ? "连接正在随版本发布重建，Turbo 会自动发起恢复连接，可以忽略此错误。"
        : "连接正在恢复。";
      return reason ? `${prefix}\n详细原因：${reason}` : prefix;
    }
    if (request?.result !== "error") return "";
    const status = Number(request?.status);
    const statusText = Number.isFinite(status) && status > 0
      ? `上游返回状态码 ${status}。`
      : "请求未成功完成。";
    return reason ? `${statusText}\n上游原因：${reason}` : `${statusText}\n上游未提供更具体原因。`;
  }

  function sequenceNumber(value) {
    const number = Number(value);
    return Number.isInteger(number) && number > 0 ? String(number).padStart(2, "0") : "—";
  }

  function observedConnectionKey(value) {
    const text = String(value ?? "").trim();
    const match = text.match(/^(?:S|连接|connection)?[-_\s]*0*(\d+)$/i);
    return match ? String(Number(match[1])) : text.toLowerCase();
  }

  function requestSessionSequence(threadId) {
    const mapped = sessionNumbers.get(String(threadId ?? "").trim());
    return sequenceNumber(mapped);
  }

  function requestConnectionSequence(request, threadId) {
    const value = request?.connectionId ?? request?.connection_id;
    const numbers = connectionNumbers.get(String(threadId ?? "").trim())?.byId;
    if (numbers && value) {
      const text = String(value).trim();
      const mapped = numbers.get(text)
        ?? Array.from(numbers.entries()).find(([id]) => observedConnectionKey(id) === observedConnectionKey(text))?.[1];
      if (mapped) return sequenceNumber(mapped);
    }
    const isHttp = request?.transport === "HTTP" || (Boolean(request?.route) && request.route !== "hybridWs");
    return isHttp ? "—（无需长连接）" : "—";
  }

  function detailField(label, value, className = "") {
    const attr = className ? ` class="${className}"` : "";
    return `<div${attr}><dt>${label}</dt><dd>${escapeHtml(value).replaceAll("\n", "<br>")}</dd></div>`;
  }

  function detailBytes(before, after, noteUnchanged = false) {
    if (!(before > 0 && after > 0)) return "—";
    const size = (bytes) => `<span class="c-detail-size">${telemetry.formatBytes(bytes)}</span>`;
    if (before === after) return size(after) + (noteUnchanged ? ' <span class="c-detail-note">未变</span>' : "");
    return `${size(before)} <span class="c-detail-size"><span class="c-detail-note">→</span> ${telemetry.formatBytes(after)}</span>`;
  }

  function detailSaving(before, after) {
    const rate = telemetry.formatRate(before, after);
    return `<span class="c-detail-saving${after < before ? " is-reduced" : ""}">节省 <b>${rate}</b></span>`;
  }

  function requestImagesMarkup(images) {
    if (images?.fallback) return '<dl class="c-detail-fallback">' + detailField("附图", "保留原图，本机未完成处理") + '</dl>';
    if (!images?.count) return "";
    const details = images.details || [];
    const format = (mime) => String(mime || "—").replace(/^image\//, "").toUpperCase();
    const rows = details.map((item, index) => {
      const from = format(item.from), to = format(item.to);
      const formats = escapeHtml(from === to ? from : `${from} → ${to}`);
      const reason = Object.hasOwn(IMAGE_RESULT_LABELS, item.reason) ? IMAGE_RESULT_LABELS[item.reason] : "保留原图";
      return `<tr><th scope="row">图 ${index + 1} <span class="c-detail-format">${formats}</span></th><td>${detailBytes(item.before, item.after)}</td><td>${reason}${item.cached ? ' <span class="c-detail-note">· 缓存</span>' : ""}</td></tr>`;
    }).join("");
    const table = rows ? `<table class="c-detail-images" aria-label="逐图处理明细"><thead><tr><th scope="col">图片 / 格式</th><th scope="col">大小（前 → 后）</th><th scope="col">处理结果</th></tr></thead><tbody>${rows}</tbody></table>` : "";
    const other = images.count > details.length ? `<p class="c-detail-note">其他附图 ${numberFormatter.format(images.count - details.length)} 张</p>` : "";
    return `<section class="c-detail-attachments"><div class="c-detail-line"><h3>附图压缩</h3>${detailSaving(images.before, images.after)}</div>
      <p class="c-detail-counts"><span>已压缩 <b>${numberFormatter.format(images.changed)} / ${numberFormatter.format(images.count)}</b> 张</span><span>缓存命中 ${numberFormatter.format(images.hits)} 张</span><span>本机处理 ${telemetry.formatDuration(images.elapsedMs)}</span></p>
      <dl class="c-detail-totals"><div><dt>图片大小</dt><dd>${detailBytes(images.before, images.after, true)}</dd></div><div><dt>请求体（压图前后）</dt><dd>${detailBytes(images.jsonBefore, images.jsonAfter, true)}</dd></div></dl>
      ${table}${other}</section>`;
  }

  function requestDetailContentMarkup(request, exception) {
    const threadId = String(request?.threadId || request?.thread_id || "").trim();
    const info = threadId ? sessionInfos.get(String(threadId)) : null;
    const suppliedSessionName = request?.sessionName || request?.session_name;
    const sessionName = suppliedSessionName && suppliedSessionName !== "—"
      ? suppliedSessionName
      : info?.name || (threadId ? sessionTitle(threadId) : "—");
    const isSubagent = Boolean(info?.isSubagent || request?.isSubagent || request?.is_subagent || request?.parentName || request?.parent_name);
    const parentName = info?.parentName || request?.parentName || request?.parent_name || "-";
    const routeName = request?.route === "hybridCapabilityHttp"
      ? "自动 → 压缩 HTTP"
      : request?.route === "hybridPolicyHttp"
        ? "策略 → 压缩 HTTP"
        : null;
    const identity = (isSubagent ? detailField("所属父会话", parentName, "c-detail-parent") : "")
      + detailField("会话名称", sessionName, "c-detail-name");
    const meta = [
      detailField("模型", request?.model || request?.modelSlug || "—"),
      detailField("会话/连接", `${requestSessionSequence(threadId)} · ${requestConnectionSequence(request, threadId)}`),
      detailField("首帧/耗时", `${telemetry.formatDuration(request?.firstFrameMs ?? request?.first_frame_ms)} / ${telemetry.formatDuration(request?.durationMs ?? request?.duration_ms)}`),
      routeName ? detailField("路由", routeName) : "",
    ].join("");
    const { rawBytes, sentBytes } = request;
    const wire = rawBytes > 0 && sentBytes > 0 ? `<div class="c-detail-wire c-detail-line"><h3>请求传输</h3><span class="c-detail-wire-size">${detailBytes(rawBytes, sentBytes, true)}</span>${detailSaving(rawBytes, sentBytes)}</div>` : "";
    return `<strong>请求详情</strong><dl class="c-detail-identity">${identity}</dl><dl class="c-detail-meta">${meta}</dl>${exception ? '<dl class="c-detail-error">' + detailField("异常", exception) + '</dl>' : ""}${wire}${requestImagesMarkup(request?.imageCompression)}${request?.platformRequestId ? '<dl class="c-detail-trace">' + detailField("平台请求号", request.platformRequestId) + '</dl>' : ""}`;
  }


  function requestDetailTooltipId(requestId) {
    return `request-detail-${String(requestId).replace(/[^a-zA-Z0-9_-]/g, "-")}`;
  }

  function requestDetailMarkup(request, exception, tooltipId, label = requestFailureLabel(request)) {
    return `<span class="c-transport__detail" tabindex="0" aria-describedby="${tooltipId}">${escapeHtml(label)}</span><div class="c-transport__tooltip c-request-detail" id="${tooltipId}" role="tooltip">${requestDetailContentMarkup(request, exception)}</div>`;
  }

  function refreshRequestDetailRows(threadId) {
    if (state.tab !== "live") return;
    const body = $("[data-request-stream]");
    const rows = Array.from(body?.querySelectorAll?.("[data-request-id]") || []);
    displayedRequests
      .filter((request) => String(request?.threadId || request?.thread_id || "") === threadId)
      .forEach((request) => {
        const row = rows.find((candidate) => candidate.dataset.requestId === String(request.id));
        const tooltip = document.getElementById?.(requestDetailTooltipId(request.id))
          || row?.querySelector?.(".c-transport__tooltip");
        if (!tooltip) return;
        const recovering = request.failurePhase === "hybridIdle";
        const releaseRebuild = recovering && Number(request.status) === 1012 && request.failureReason === "service restarting";
        tooltip.innerHTML = requestDetailContentMarkup(request, requestFailureDetail(request, { releaseRebuild, recovering }));
        if (activeNetworkTooltip?.tooltip === tooltip) positionNetworkTooltip(activeNetworkTooltip.trigger);
      });
  }

  function formatCodexState() {
    const labels = {
      checking: "检查中",
      restart_required: "需要重启",
      waiting_start: "等待启动",
      restarting: "正在重启",
      waiting_request: "等待请求",
      active: "已生效",
      restart_failed: "重启失败",
    };
    return labels[String(state.codexState).toLowerCase()] ?? "待确认";
  }

  function codexStatus() {
    const codex = String(state.codexState).toLowerCase();
    if (codex === "active") return "verified";
    if (codex === "restart_required") return "required";
    if (codex === "restart_failed") return "blocked";
    return "waiting";
  }

  function formatState(key, noWebsocketModels) {
    if (key === "activation-summary") return activationSummary(noWebsocketModels);
    const configState = String(state.configState ?? "unknown").toUpperCase();
    const starting = configState === "STARTING";
    const needsHttps = configState === "NEEDS_HTTPS";
    const observed = runtimeObserved();
    const preparingUpdate = pendingAction === "install-update" && ["idle", "available", "downloaded", "error", "checking"].includes(String(state.updateState).toLowerCase());
    const values = {
      "runtime-mode": invoke ? "DESKTOP" : "PREVIEW",
      "service-label": `${invoke ? "AI Cove" : "PREVIEW"} / ${starting ? "正在读取状态" : needsHttps ? "上游需要 HTTPS" : state.serviceHealthy ? "本地服务正常" : "本地服务异常"}`,
      "service-title": starting ? "正在读取状态" : needsHttps ? "请将上游改为 HTTPS" : state.serviceHealthy ? "已连接并生效" : "通道未就绪",
      endpoint: state.endpoint || "—",
      "config-state": formatConfigState(),
      "config-message": state.configMessage || "—",
      provider: state.provider || "—",
      upstream: state.upstream || "—",
      "compression-verified": formatVerification(),
      compression: state.compressionEnabled ? "开" : "关",
      websocket: state.websocketEnabled ? "开" : "关",
      "websocket-status": formatWebsocketStatus(),
      "websocket-detail": state.websocketEnabled ? "扩展由上游协商" : "未启用",
      "websocket-handshakes": numberFormatter.format(Number(state.websocketHandshakes) || 0),
      "http-fallbacks": numberFormatter.format(Number(state.httpFallbacks) || 0),
      "hybrid-ws": numberFormatter.format(Number(state.hybridWs) || 0),
      "hybrid-cold-start-http": numberFormatter.format(Number(state.hybridColdStartHttp) || 0),
      "hybrid-recovery-http": numberFormatter.format(Number(state.hybridRecoveryHttp) || 0),
      "hybrid-policy-http": numberFormatter.format(Number(state.hybridPolicyHttp) || 0),
      "hybrid-capability-http": numberFormatter.format(Number(state.hybridCapabilityHttp) || 0),
      "direct-http": numberFormatter.format((Number(state.directHttp) || 0) + (Number(state.hybridCapabilityHttp) || 0) + (Number(state.hybridPolicyHttp) || 0)),
      autostart: state.autostartEnabled ? "开" : "关",
      dock: state.dockVisible ? "开" : "关",
      restart: pendingAction === "restart-codex" || state.codexState === "restarting"
        ? "正在重启…"
        : state.codexState === "waiting_start" ? "启动 Codex"
          : state.codexState === "restart_failed" ? "重试启动 Codex" : "重启 Codex",
      requests: numberFormatter.format(totalRequests()),
      "raw-bytes": telemetry.formatBytes((Number(state.rawBytes) || 0) + (Number(state.websocketRawBytes) || 0)),
      "sent-bytes": telemetry.formatBytes((Number(state.sentBytes) || 0) + (Number(state.websocketSentBytes) || 0)),
      ratio: telemetry.formatRate(
        (Number(state.rawBytes) || 0) + (Number(state.websocketRawBytes) || 0),
        (Number(state.sentBytes) || 0) + (Number(state.websocketSentBytes) || 0),
      ),
      "update-state": preparingUpdate ? "准备中" : formatUpdateState(),
      "update-message": preparingUpdate ? "正在准备更新，请稍候…" : state.updateMessage || "—",
      "update-progress": `${Math.max(0, Math.min(100, Number(state.updateProgress) || 0))}%`,
      "service-runtime": starting ? "正在读取" : needsHttps ? "需要调整" : state.serviceHealthy ? "正常" : "离线",
      "restart-runtime": formatCodexState(),
      "http-zstd-runtime": !state.compressionEnabled ? "已关闭" : state.compressionVerified ? "已验证" : "待验证",
      "websocket-runtime": !state.websocketEnabled ? "已关闭" : state.websocketVerified ? "已验证" : String(state.websocketState).toLowerCase() === "failed" ? "连接失败" : "待验证",
      "websocket-zstd-runtime": !state.websocketEnabled ? "已关闭" : state.websocketZstdVerified ? "已验证" : "待验证",
      "service-prerequisite": starting ? "检查中" : needsHttps ? "待调整" : state.serviceHealthy ? "正常" : "异常",
      "config-prerequisite": starting ? "检查中" : configReady() ? "已生效" : formatConfigState(),
      "restart-prerequisite": formatCodexState(),
      "http-status": needsHttps ? "等待配置" : state.serviceHealthy ? "通道可用" : "通道不可用",
      "http-zstd-status": !state.compressionEnabled ? "已关闭" : state.compressionVerified ? "压缩已验证" : "等待验证",
      "websocket-handshake-status": !state.websocketEnabled ? "已关闭" : needsHttps ? "等待配置" : state.websocketVerified ? "连接已验证" : "等待连接",
      "websocket-zstd-status": !state.websocketEnabled ? "已关闭" : needsHttps ? "等待配置" : state.websocketZstdVerified ? "压缩已验证" : "等待验证",
      "observed-state": observed ? "OBSERVED / LIVE" : "OBSERVED / WAITING",
      "stream-state": starting ? "WAITING" : needsHttps ? "CONFIG_REQUIRED" : state.serviceHealthy ? (observed ? "ACTIVE" : "IDLE") : "OFFLINE",
    };
    return String(values[key] ?? "");
  }

  function isAiCoveUpstream(value) {
    try {
      const host = new URL(String(value)).hostname.toLowerCase().replace(/\.$/, "");
      return host.endsWith(".ai-cove.com");
    } catch {
      return false;
    }
  }

  function renderUpstreamMarker() {
    const marker = $("[data-upstream-non-ai]");
    if (!marker) return;
    const upstream = String(state.upstream || "");
    const visible = upstream !== "" && upstream !== "—" && !isAiCoveUpstream(upstream);
    marker.title = "非 AI Cove";
    marker.setAttribute("aria-label", "非 AI Cove");
    setConditionalVisibility(marker, visible);
  }

  function statusFor(key) {
    if (key.startsWith("service")) {
      const configState = String(state.configState).toLowerCase();
      return state.serviceHealthy ? "verified" : configState === "starting" ? "waiting" : configState === "needs_https" ? "required" : "blocked";
    }
    if (key.startsWith("config")) {
      const configState = String(state.configState).toLowerCase();
      return configReady() ? "verified" : configState === "starting" ? "waiting" : configState === "needs_https" ? "required" : "blocked";
    }
    if (key.startsWith("restart")) return codexStatus();
    if (key.startsWith("http-zstd")) return !state.compressionEnabled ? "disabled" : state.compressionVerified ? "verified" : "waiting";
    if (key === "http-status") return state.serviceHealthy ? "verified" : String(state.configState).toLowerCase() === "needs_https" ? "required" : "blocked";
    if (key.startsWith("websocket-zstd")) return !state.websocketEnabled ? "disabled" : state.websocketZstdVerified ? "verified" : "waiting";
    if (key.startsWith("websocket")) return !state.websocketEnabled ? "disabled" : state.websocketVerified ? "verified" : String(state.websocketState).toLowerCase() === "failed" ? "blocked" : "waiting";
    return "";
  }

  function activationVerifiedCount() {
    return [
      statusFor("service-prerequisite") === "verified",
      statusFor("config-prerequisite") === "verified",
      statusFor("restart-prerequisite") === "verified",
      statusFor("http-status") === "verified" && statusFor("http-zstd-status") === "verified",
      statusFor("websocket-handshake-status") === "verified" && statusFor("websocket-zstd-status") === "verified",
    ].filter(Boolean).length;
  }

  function liveRecovery() {
    const configState = String(state.configState).toLowerCase();
    if (configState === "starting" && !state.technicalDetail) return null;
    if (configState === "needs_https") {
      return {
        title: "上游需要 HTTPS",
        message: state.configMessage || "当前上游使用 HTTP，请改为 HTTPS 后重试接管。",
        action: "retry-takeover",
        label: "重试接管",
        detail: state.technicalDetail,
      };
    }
    if (!state.serviceHealthy) {
      return {
        title: "本地服务离线",
        message: "Turbo 无法读取本地通道，请前往配置页检查服务与上游。",
        action: "open-config",
        label: "查看配置",
        detail: state.technicalDetail,
      };
    }
    if (!configReady()) {
      const retryable = ["blocked", "conflict", "error"].includes(configState)
        && !state.aiCoveUpstreamFixAvailable;
      const messages = {
        blocked: "Turbo 尚未完成配置，请重试后再次验证。",
        conflict: "Codex 配置已被外部修改，请重新应用 Turbo 配置。",
        error: "配置没有成功写入，请重试并查看技术详情。",
        missing: "没有找到 Codex 配置，请先打开 Codex 完成初始化。",
        warning: "当前上游需要确认，请在配置页完成选择。",
      };
      return {
        title: configState === "conflict" ? "配置发生冲突" : "配置尚未生效",
        message: messages[configState] ?? "请前往配置页完成检查。",
        action: retryable ? "retry-takeover" : "open-config",
        label: retryable ? "重试配置" : "查看配置",
        detail: state.technicalDetail,
      };
    }
    if (state.codexState === "restart_failed") {
      return {
        title: "Codex 重启失败",
        message: state.configMessage || "Codex 未能重新启动，请手动打开 Codex 后重试。",
        action: "restart-codex",
        label: "重试启动 Codex",
        detail: state.technicalDetail,
      };
    }
    if (state.websocketEnabled && String(state.websocketState).toLowerCase() === "failed") {
      return {
        title: "WebSocket 连接失败",
        message: "请求已自动回退到 HTTP，可在配置页检查 WebSocket 设置。",
        action: "open-config",
        label: "查看配置",
        detail: state.technicalDetail,
      };
    }
    if (state.websocketEnabled && state.codexState === "active") {
      const cutoff = Date.now() - HTTP_DEGRADATION_WINDOW_MS;
      const responses = (Array.isArray(state.recentRequests) ? state.recentRequests : [])
        .filter((request) => request.path === "/v1/responses" && Number(request.timestampMs) >= cutoff);
      const latestResponse = responses.at(-1);
      const directHttp = responses.filter((request) => request.route === "directHttp" && !isNetworkIssue(request));
      const timestamps = directHttp.map((request) => Number(request.timestampMs));
      const sustained = directHttp.length >= HTTP_DEGRADATION_MIN_REQUESTS
        && latestResponse?.route === "directHttp"
        && !isNetworkIssue(latestResponse)
        && directHttp.length / responses.length >= 0.8
        && Math.max(...timestamps) - Math.min(...timestamps) >= HTTP_DEGRADATION_MIN_SPAN_MS;
      if (sustained) {
        const websocketRecovered = responses.some((request) => request.route === "hybridWs" && request.result === "success");
        return {
          title: websocketRecovered ? "部分旧任务仍在使用 HTTP" : "Codex 可能仍在使用 HTTP",
          message: websocketRecovered
            ? "Turbo 的 WebSocket 已恢复，但部分旧任务仍停留在 HTTP。建议完成当前操作后重启 Codex。"
            : "Turbo 配置正常，但部分任务近期持续未建立 WebSocket。建议完成当前任务后重启 Codex。",
          action: "restart-codex",
          label: "重启 Codex",
        };
      }
    }
    return null;
  }

  function reduceMotion() {
    return Boolean(window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches);
  }

  function cancelMotion(target) {
    target?.getAnimations?.().forEach((animation) => animation.cancel());
  }

  function playMotion(target, keyframes, duration) {
    if (!target?.animate || reduceMotion()) return;
    cancelMotion(target);
    return target.animate(keyframes, { duration, easing: motion.easing });
  }

  function setConditionalVisibility(target, visible) {
    const wasHidden = target.hidden;
    if (!visible) cancelMotion(target);
    target.hidden = !visible;
    if (visible && wasHidden) playMotion(target, [{ opacity: 0 }, { opacity: 1 }], motion.revealMs);
  }

  function renderLiveRecovery() {
    const container = $("[data-live-recovery]");
    if (!container) return;
    const recovery = liveRecovery();
    setConditionalVisibility(container, Boolean(recovery));
    if (!recovery) return;
    const title = $("[data-live-recovery-title]");
    const message = $("[data-live-recovery-message]");
    const action = $("[data-live-recovery-action]");
    const details = $("[data-live-recovery-details]");
    const detail = $("[data-live-recovery-detail]");
    if (title) title.textContent = recovery.title;
    if (message) message.textContent = recovery.message;
    if (action) {
      action.dataset.action = recovery.action;
      action.textContent = recovery.label;
    }
    if (details) details.hidden = !recovery.detail;
    if (detail) detail.textContent = recovery.detail || "";
  }

  function renderVisibility(noWebsocketModels) {
    const configState = String(state.configState).toLowerCase();
    const updateState = String(state.updateState).toLowerCase();
    const visible = {
      dock: Boolean(state.dockControlAvailable),
      "websocket-no-models": noWebsocketModels,
      "websocket-verification": !noWebsocketModels,
      "non-ai-cove": !state.aiCoveUpstream && !state.aiCoveUpstreamFixAvailable,
      "ai-cove-upstream": Boolean(state.aiCoveUpstreamFixAvailable),
      "confirm-non-ai-cove": configState === "warning" && !state.nonAiCoveConfirmed,
      retry: !state.aiCoveUpstreamFixAvailable && (configState === "blocked" || configState === "needs_https" || (configState === "conflict" && !state.serviceHealthy)),
      "install-update": ["available", "downloaded", "downloading", "installing", "error"].includes(updateState),
      "update-progress": ["downloading", "installing"].includes(updateState),
    };
    all("[data-visible]").forEach((target) => {
      const key = target.dataset.visible;
      setConditionalVisibility(target, Boolean(visible[key]));
      if (key === "websocket-no-models" && !noWebsocketModels) closeNetworkTooltip(target);
    });
  }

  function renderControls() {
    const updateState = String(state.updateState).toLowerCase();
    const updateBusy = ["downloading", "installing"].includes(updateState);
    const dirtyModelSettings = modelSettingsDirty();
    const modelSettingsBusy = Boolean(pendingAction);
    const catalogProblem = state.catalog?.problem;
    const pressed = {
      "toggle-compression": state.compressionEnabled,
      "toggle-websocket": state.websocketEnabled,
      "toggle-autostart": state.autostartEnabled,
      "toggle-dock": state.dockVisible,
    };
    all("[data-action]").forEach((control) => {
      const action = control.dataset.action;
      const managed = Object.hasOwn(actions, action);
      if (action === "repair-model-catalog") {
        const repairing = pendingAction === action;
        control.hidden = !catalogProblem?.canRepair;
        control.disabled = modelSettingsBusy;
        control.setAttribute("aria-busy", String(repairing));
      }
      if (action === "create-model" || action === "discover-models") {
        control.disabled = modelSettingsBusy || Boolean(catalogProblem);
      }
      if (action === "save-model-settings" || action === "undo-model-settings") {
        const dirty = dirtyModelSettings;
        const actionPending = pendingAction === action;
        control.disabled = modelSettingsBusy || !dirty || (action === "save-model-settings" && Boolean(catalogProblem));
        control.hidden = modelSettingsBusy || !dirty;
        control.dataset.status = actionPending ? "pending" : dirty ? "ready" : "idle";
        control.setAttribute("aria-busy", String(actionPending));
      }
      if (action === "delete-model") {
        const protectedModel = modelDeleteProtected(control);
        control.disabled = modelSettingsBusy || Boolean(catalogProblem) || protectedModel;
        control.setAttribute("aria-disabled", String(Boolean(catalogProblem) || protectedModel));
        control.setAttribute("aria-busy", String(pendingAction === action));
      }
      if (managed) {
        const actionPending = pendingAction === action || (action === "install-update" && updateBusy);
        control.disabled = Boolean(pendingAction) || actionPending;
        control.dataset.status = actionPending ? "pending" : "idle";
        control.setAttribute("aria-busy", String(actionPending));
      }
      if (action === "install-update") {
        control.textContent = pendingAction === action || updateBusy
          ? "更新中"
          : updateState === "error" ? "重新下载" : "安装更新";
      }
      if (action === "restart-codex") {
        const codex = String(state.codexState).toLowerCase();
        const codexRestartRequired = ["restart_required", "waiting_start", "restart_failed"].includes(codex);
        const catalogRestartRequired = Object.hasOwn(control.dataset, "catalogRestart") && Boolean(state.catalog?.restartRequired);
        control.dataset.required = String(codexRestartRequired || catalogRestartRequired);
        if (Object.hasOwn(control.dataset, "restartHint")) {
          const title = codex === "waiting_start"
            ? "Codex 尚未运行，启动后会加载 Turbo 配置。"
            : codex === "restart_failed"
              ? "上次启动未完成，可以重试或手动打开 Codex。"
              : "配置已写入，重启后会重新验证传输通道。";
          control.setAttribute("title", title);
          control.setAttribute("aria-label", `${formatState("restart")}：${title}`);
        }
      }
      if (Object.hasOwn(pressed, action)) {
        control.dataset.enabled = String(pressed[action]);
        control.setAttribute("aria-pressed", String(pressed[action]));
      }
    });
    const showDraftActions = dirtyModelSettings && !modelSettingsBusy;
    const catalog = $(".b-model-catalog");
    if (catalog) catalog.dataset.dirty = String(showDraftActions);
    const draftActions = $("[data-model-catalog-draft-actions]");
    if (draftActions) draftActions.hidden = !showDraftActions;
    const catalogActions = $("[data-model-catalog-actions]");
    if (catalogActions) catalogActions.hidden = !showDraftActions && !state.catalog?.restartRequired && !catalogProblem;
  }

  function catalogListSignature(models) {
    return JSON.stringify((models || []).map(({ slug, visibility, priority }) => ({ slug, visibility, priority })));
  }

  function policySignature(policy) {
    const models = Object.entries(policy?.models || {}).sort(([left], [right]) => left.localeCompare(right));
    return JSON.stringify({ defaultTransport: policy?.defaultTransport || "auto", models });
  }

  function catalogListDirty() {
    return Boolean(catalogDraft) && catalogListSignature(catalogDraft) !== catalogListSignature(state.catalog?.models);
  }

  function codexContextLimit(slug) {
    const cap = state.catalog?.codexContextLimits?.[slug];
    return Number.isSafeInteger(cap) && cap > 0 ? cap : null;
  }

  function contextMinimum(cap) {
    return cap !== null && cap < MODEL_CONTEXT_MIN ? 1 : MODEL_CONTEXT_MIN;
  }

  function modelIsComplete(model) {
    const max = Number(model?.maxContextWindow);
    const current = Number(model?.contextWindow);
    const levels = model?.supportedReasoningLevels || [];
    const minimum = contextMinimum(codexContextLimit(model?.slug));
    return Number.isFinite(max)
      && max >= minimum
      && Number.isFinite(current)
      && current >= minimum
      && current <= max
      && levels.length > 0
      && levels.some((level) => level.effort === model?.defaultReasoningLevel);
  }

  function policyDraftDirty() {
    return Boolean(modelPolicyDraft) && policySignature({ defaultTransport: state.modelPolicy?.defaultTransport, models: modelPolicyDraft }) !== policySignature(state.modelPolicy);
  }

  function modelSettingsDirty() {
    return catalogListDirty() || policyDraftDirty();
  }

  function editorDraftDirty() {
    return Boolean(editorDraft && editorTouchedFields.size);
  }

  function visibilityIcon(visible) {
    return visible
      ? '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M2.5 12s3.5-5 9.5-5 9.5 5 9.5 5-3.5 5-9.5 5-9.5-5-9.5-5Z"/><circle cx="12" cy="12" r="2.5"/></svg>'
      : '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="m3 3 18 18M10.6 6.2A10.7 10.7 0 0 1 12 6c6 0 9.5 6 9.5 6a17.4 17.4 0 0 1-3.1 3.3M6.1 6.8C3.7 8.3 2.5 12 2.5 12s3.5 5 9.5 5c1 0 1.9-.2 2.7-.4"/><path d="M9.9 9.9a3 3 0 0 0 4.2 4.2"/></svg>';
  }

  function syncVisibilityButton(button, model) {
    const visible = model.visibility === "list";
    const label = visible ? `隐藏 ${model.displayName || model.slug}` : `显示 ${model.displayName || model.slug}`;
    button.innerHTML = visibilityIcon(visible);
    button.setAttribute("aria-label", label);
    button.setAttribute("aria-pressed", String(visible));
    button.title = label;
  }

  function syncTransportButtons(row, transport) {
    row?.querySelectorAll?.("[data-model-transport]")?.forEach((button) => {
      button.setAttribute("aria-pressed", String(button.dataset.modelTransport === transport));
    });
  }

  function catalogModels() {
    if (!catalogDraft) catalogDraft = (state.catalog?.models ?? []).map((model) => ({ ...model }));
    return catalogDraft;
  }

  function policyModels() {
    if (!modelPolicyDraft) modelPolicyDraft = { ...(state.modelPolicy?.models || {}) };
    return modelPolicyDraft;
  }

  function capabilityBadge(slug) {
    const capability = state.transportCapabilities?.[slug];
    const autoPolicy = (state.modelPolicy?.models?.[slug] || state.modelPolicy?.defaultTransport || "auto") === "auto";
    const wsTooltip = "来自于 AI Cove 的模型能力：支持 Hybrid WebSocket 加速，建议配置传输方式：自动。";
    const httpTooltip = "来自于 AI Cove 的模型能力：支持 压缩 HTTP，建议配置传输方式：HTTP。无需 WS 预热。";
    const unavailableTooltip = "来自于 AI Cove 的提示：当前密钥或分组下此模型暂不可用";
    const unavailable = modelCapabilityUnavailable(capability);
    const isWs = state.websocketEnabled && autoPolicy && capability?.transport === "websocket";
    const pending = !capability || capability.reasonCode === "capability_expired";
    const label = !capability
      ? autoPolicy ? "自动 → 压缩 HTTP" : "压缩 HTTP"
      : unavailable
      ? "不可用"
      : isWs ? "WS 可用" : autoPolicy ? "自动 → 压缩 HTTP" : "压缩 HTTP";
    const tooltip = pending
      ? (!capability ? "能力尚未确认，暂用 HTTP；无需 WS 预热" : "能力已过期，暂用 HTTP；无需 WS 预热")
      : unavailable
      ? capability.reasonCode === "model_not_allowed" ? unavailableTooltip : (capability.reasonCode || "")
      : isWs ? wsTooltip : httpTooltip;
    const tooltipId = `model-capability-tooltip-${encodeURIComponent(slug)}`;
    return `<span class="state-indicator b-model-capability c-transport__detail" data-status="${unavailable ? "blocked" : pending ? "pending" : "verified"}" tabindex="0" aria-describedby="${escapeHtml(tooltipId)}">${label}<span class="c-transport__tooltip b-model-capability__tooltip" id="${escapeHtml(tooltipId)}" role="tooltip">${escapeHtml(tooltip)}</span></span>`;
  }

  function modelContextLabel(model) {
    const current = Number(model.contextWindow);
    const maximum = Number(model.maxContextWindow);
    if (!Number.isFinite(current) || !Number.isFinite(maximum)) return "上下文待确认";
    return "上下文 " + Math.round(current / 1000) + "k / " + Math.round(maximum / 1000) + "k";
  }

  function modelReasoningLabel(model) {
    const levels = (model.supportedReasoningLevels || []).map((level) => level.effort).filter(Boolean);
    return levels.length ? "思考 " + levels.join(" / ") : "思考待确认";
  }

  function modelSourceLabel(model) {
    const source = model.fieldSources?.contextWindow || model.fieldSources?.maxContextWindow || "";
    return source === "模板" || source === "待确认" ? "" : source;
  }

  function modelSlugMarkup(model, modelLabel) {
    const normalize = (value) => String(value).toLowerCase().replaceAll(/[^a-z0-9]/g, "");
    return normalize(model.slug) === normalize(modelLabel)
      ? ""
      : '<code>' + escapeHtml(model.slug) + '</code>';
  }

  function modelTrashIcon() {
    return '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M7 7l1 13h8l1-13M10 11v5M14 11v5"/></svg>';
  }

  function codexRootCatalogAvailable() {
    const metadata = (state.catalog ?? desktopStatus.catalog)?.metadata;
    return metadata?.rootAvailable === true && metadata?.rootSourceType === "bundled_cli";
  }

  function modelRootPresence(model) {
    if (!codexRootCatalogAvailable()) return "unknown";
    if (model?.rootPresence === true) return "present";
    if (model?.rootMissing === true) return "missing";
    return "unknown";
  }

  const ROOT_MODEL_MISSING_LABEL = "Codex 新版本已删除此模型，建议用户删除";
  const ROOT_MODEL_PROTECTED_LABEL = "此模型为 Codex 预设模型，暂不支持删除";

  function rootModelStatusMarkup(model) {
    return modelRootPresence(model) === "missing"
      ? '<span class="b-model-row__root-status" tabindex="0" role="img" aria-label="' + ROOT_MODEL_MISSING_LABEL + '" data-tooltip="' + ROOT_MODEL_MISSING_LABEL + '">!</span>'
      : "";
  }

  function modelDeleteProtected(control) {
    const slug = control?.closest?.("[data-model-slug]")?.dataset?.modelSlug;
    return modelRootPresence(catalogModels().find((model) => model.slug === slug)) === "present";
  }

  function catalogRootSourceLabel(value) {
    const labels = {
      file: "接管前源文件",
      bundled_cli: "Codex 内置目录",
      bundledCli: "Codex 内置目录",
    };
    return labels[String(value || "")] || String(value || "未记录");
  }

  function catalogTimeLabel(value) {
    const raw = String(value || "").trim();
    if (!raw) return "未记录";
    const numeric = Number(raw);
    const parsed = /^\d{10,}$/.test(raw) && Number.isFinite(numeric) ? new Date(raw.length <= 10 ? numeric * 1_000 : numeric) : new Date(raw);
    return Number.isNaN(parsed.getTime()) ? raw : parsed.toLocaleString("zh-CN", { hour12: false });
  }

  function catalogInfoTooltip(catalog) {
    const metadata = catalog?.metadata || {};
    const unavailableReason = String(metadata.rootUnavailableReason || "").trim();
    const unavailableAt = metadata.rootUnavailableAt;
    const managedPath = catalog?.path || "~/.codex/model-catalogs/ai_cove_turbo.json";
    const fields = [
      ["模型候选源文件", managedPath],
      ["根目录来源", catalogRootSourceLabel(metadata.rootSourceType)],
      ["Codex 版本", metadata.rootCodexVersion || metadata.rootClientVersion || "未记录"],
      ["最近读取", catalogTimeLabel(metadata.rootLastReadAt)],
      ["最近成功同步", catalogTimeLabel(metadata.rootLastSyncedAt)],
    ];
    if (metadata.rootAvailable !== true && (unavailableReason || unavailableAt)) {
      fields.push(["根目录状态", `不可用${unavailableReason ? "：" + unavailableReason : ""}${unavailableAt ? " · " + catalogTimeLabel(unavailableAt) : ""}`]);
    }
    return fields.map(([label, value]) => `${label}：${value}`).join("\n");
  }

  function modelCatalogMarkup() {
    const policies = policyModels();
    // aria-pressed="${String(transport === "auto")}" remains the transport DOM contract.
    return catalogModels().map((model) => {
      const transport = policies[model.slug] || "auto";
      const modelLabel = model.displayName || model.slug;
      const confirmationClass = modelIsComplete(model) ? "" : " b-model-row__confirm";
      const context = modelContextLabel(model);
      const source = modelSourceLabel(model);
      const counts = state.catalog?.differenceCounts || {};
      const differenceCount = Object.hasOwn(counts, model.slug) ? counts[model.slug] : 0;
      const visible = model.visibility === "list";
      const visibilityLabel = visible ? "隐藏 " + modelLabel : "显示 " + modelLabel;
      const rootPresence = modelRootPresence(model);
      const deleteProtected = rootPresence === "present";
      const deleteLabel = deleteProtected
        ? ROOT_MODEL_PROTECTED_LABEL
        : pendingDeleteSlug === model.slug ? "确认删除 " + modelLabel : "删除 " + modelLabel;
      const deleteControl = '<button class="b-model-row__delete" type="button" data-action="delete-model" data-model-delete' + (deleteProtected ? ' disabled aria-disabled="true"' : "") + ' aria-label="' + escapeHtml(deleteLabel) + '"' + (deleteProtected ? "" : ' title="' + escapeHtml(deleteLabel) + '"') + ">" + modelTrashIcon() + "</button>";
      const deleteMarkup = deleteProtected
        ? '<span class="b-model-row__delete-hint" tabindex="0" role="img" aria-label="' + escapeHtml(deleteLabel) + '" data-tooltip="' + escapeHtml(deleteLabel) + '">' + deleteControl + "</span>"
        : deleteControl;
      // Fast 暂停：恢复时启用开关和下方动作区的 fastMarkup。
      /*
      const fastMarkup = /^gpt-.+/i.test(model.slug)
        ? '<label class="b-model-fast"><span>Fast</span><input type="checkbox" switch role="switch" data-model-fast aria-label="' + escapeHtml(modelLabel) + ' Fast 模式" aria-describedby="model-fast-description"><span class="b-switch" aria-hidden="true"><i></i></span></label>'
        : "";
      */
      const differenceMarkup = differenceCount
        ? '<button type="button" class="b-model-row__differences" data-model-differences="' + escapeHtml(model.slug) + '" aria-label="查看 ' + escapeHtml(modelLabel) + ' 的 ' + differenceCount + ' 项差异" title="查看差异" aria-haspopup="dialog" aria-controls="catalog-differences-dialog"><span>查看差异</span><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 8h17l-3-3m4 11H4l3 3"/></svg></button>'
        : '';
      const sourceMarkup = !differenceCount && source && source !== "上游" && source !== "冲突"
        ? '<span data-model-source="' + escapeHtml(source) + '">' + escapeHtml(source) + '</span>' : '';
      return '<article class="b-model-row" draggable="false" data-model-slug="' + escapeHtml(model.slug) + '"><button class="b-model-row__drag" type="button" draggable="true" data-model-drag-handle aria-label="拖动 ' + escapeHtml(modelLabel) + ' 调整优先级" title="拖动调整优先级"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="8" cy="6" r="1.5"/><circle cx="16" cy="6" r="1.5"/><circle cx="8" cy="12" r="1.5"/><circle cx="16" cy="12" r="1.5"/><circle cx="8" cy="18" r="1.5"/><circle cx="16" cy="18" r="1.5"/></svg></button><span class="b-model-row__copy"><span class="b-model-row__identity">' + rootModelStatusMarkup(model) + '<strong>' + escapeHtml(modelLabel) + '</strong>' + modelSlugMarkup(model, modelLabel) + '</span><span class="b-model-row__details' + confirmationClass + '"><span>' + escapeHtml(context) + '</span>' + sourceMarkup + '</span>' + capabilityBadge(model.slug) + '<div class="b-transport-toggle" role="group" aria-label="传输方式：' + escapeHtml(modelLabel) + '"><button class="b-transport-toggle__option" type="button" data-model-transport="auto" aria-pressed="' + String(transport === "auto") + '">自动</button><button class="b-transport-toggle__option" type="button" data-model-transport="http" aria-pressed="' + String(transport === "http") + '">HTTP</button></div></span><span class="b-model-row__actions">' + /* fastMarkup + */ differenceMarkup + '<button class="b-model-row__edit" type="button" data-model-edit aria-label="编辑 ' + escapeHtml(modelLabel) + '">编辑</button><button class="b-model-row__copy-action" type="button" data-model-copy aria-label="复制 ' + escapeHtml(modelLabel) + '">复制</button><button class="b-model-row__visibility" type="button" data-model-visibility-toggle aria-pressed="' + String(visible) + '" aria-label="' + escapeHtml(visibilityLabel) + '" title="' + escapeHtml(visibilityLabel) + '">' + visibilityIcon(visible) + '</button>' + deleteMarkup + '</span></article>';
    }).join("");
  }
  function catalogRows() {
    return Array.from(document.querySelectorAll?.("[data-model-slug]") || []);
  }

  function clearCatalogDragState() {
    catalogRows().forEach((row) => row.classList?.remove?.("is-dragging", "is-drop-target"));
    draggedCatalogSlug = "";
    draggedCatalogTargetSlug = "";
    catalogPointerDrag = null;
  }

  function commitCatalogReorder(sourceSlug, targetSlug) {
    if (!sourceSlug || !targetSlug || sourceSlug === targetSlug) return false;
    const models = catalogModels();
    const from = models.findIndex((model) => model.slug === sourceSlug);
    const to = models.findIndex((model) => model.slug === targetSlug);
    if (from < 0 || to < 0) return false;
    const [moved] = models.splice(from, 1);
    models.splice(to, 0, moved);
    models.forEach((model, index) => { model.priority = index + 1; });
    return true;
  }

  function renderModelCatalog(force = false) {
    const catalog = state.catalog ?? desktopStatus.catalog;
    const info = $("[data-model-catalog-info]");
    const list = $("[data-model-catalog-list]");
    const message = $("[data-model-catalog-message]");
    const restart = $("[data-model-catalog-restart]");
    const models = catalogModels();
    const visibleCount = models.filter((model) => model.visibility === "list").length;
    const totalCount = models.length;
    const count = $("[data-model-catalog-count]");
    const visible = $("[data-model-catalog-visible-count]");
    const total = $("[data-model-catalog-total-count]");
    const metadata = $("[data-model-catalog-meta]");
    if (count) count.textContent = String(totalCount);
    const differenceTotal = $("[data-catalog-difference-total]");
    if (differenceTotal) differenceTotal.textContent = String(Object.values(catalog.differenceCounts || {}).reduce((sum, n) => sum + n, 0));
    if (visible) visible.textContent = String(visibleCount);
    if (total) total.textContent = String(totalCount);
    if (metadata) {
      const source = catalog.metadata?.sourceVersion ? "来源 " + catalog.metadata.sourceVersion : catalog.metadata?.sourceUrl ? "已记录上游来源" : "来源待记录";
      const lifecycle = catalog.loaded ? catalog.requestVerified ? "已加载 · 请求已验证" : "已加载 · 等待请求" : catalog.restartRequired ? "待重启 Codex" : "尚未加载";
      const syncState = String(catalog.syncState || catalog.sync_status || "").trim();
      const syncMessage = String(catalog.syncMessage || catalog.sync_message || "").trim();
      metadata.textContent = [source, lifecycle, syncState, syncMessage].filter(Boolean).join(" · ");
    }
    if (info) {
      const tooltip = catalogInfoTooltip(catalog);
      info.dataset.tooltip = tooltip;
      info.setAttribute("aria-label", tooltip.replaceAll("\n", "；"));
    }
    const ordinaryMessage = modelCatalogActionMessage
            || (state.modelPolicy?.reason ? `传输策略读取失败，已保留上次有效策略：${state.modelPolicy.reason}。` : "")
            || (state.transportCapabilityReason ? `模型能力刷新失败，已保留上次有效能力：${state.transportCapabilityReason}。` : "");
    const nextMessage = pendingAction === "repair-model-catalog" ? "正在修复模型目录…"
      : catalogRepairError ? "模型目录未能修复，请查看技术详情。"
      : catalog.problem?.message || (catalog.state === "conflict"
        ? "Codex 配置中的目录指针已被外部修改，模型候选仍保持当前接管状态。"
        : catalog.state === "error" ? "模型候选目录未能保存，请重试并查看技术详情。"
        : ordinaryMessage);
    const detail = catalogRepairError || catalog.problem?.detail || (catalog.state === "error" ? state.technicalDetail : "") || "";
    const detailPanel = $("[data-model-catalog-error]");
    const detailText = $("[data-model-catalog-error-detail]");
    if (message && message.textContent !== nextMessage) message.textContent = nextMessage;
    if (detailPanel) detailPanel.hidden = !detail;
    if (detailText && detailText.textContent !== detail) detailText.textContent = detail;
    if (restart) {
      restart.hidden = !catalog.restartRequired;
    }
    if (!list) return;
    const catalogReadOnly = Boolean(catalog.problem);
    if (catalogReadOnly && (catalogPointerDrag || draggedCatalogSlug)) {
      const drag = catalogPointerDrag;
      if (drag?.handle.hasPointerCapture?.(drag.pointerId)) drag.handle.releasePointerCapture(drag.pointerId);
      clearCatalogDragState();
    }
    const markup = modelCatalogMarkup();
    const canReplaceRows = force || !(draggedCatalogSlug || draggedCatalogTargetSlug || list.contains?.(document.activeElement));
    if (canReplaceRows && markup !== renderedModelCatalogMarkup) {
      const scrollTop = Number(list.scrollTop) || 0;
      list.innerHTML = markup;
      list.scrollTop = scrollTop;
      renderedModelCatalogMarkup = markup;
    }
    all("[data-model-drag-handle], [data-model-transport], [data-model-visibility-toggle], [data-model-edit], [data-model-copy]").forEach((control) => {
      control.disabled = catalogReadOnly;
      if (Object.hasOwn(control.dataset, "modelDragHandle")) control.draggable = !catalogReadOnly;
    });
    /*
    const fastUnavailable = $("[data-model-fast-unavailable]");
    if (fastUnavailable) fastUnavailable.hidden = state.aiCoveUpstream;
    all("[data-model-fast]").forEach((control) => {
      const slug = control.closest("[data-model-slug]").dataset.modelSlug;
      control.checked = state.fastModels.includes(slug);
      control.disabled = catalogReadOnly || !state.serviceHealthy || !state.aiCoveUpstream
        || !catalog.models.some((model) => model.slug === slug);
    });
    */
  }

  /*
  async function setModelFast(control) {
    const slug = control.closest("[data-model-slug]").dataset.modelSlug;
    const enabled = control.checked;
    control.checked = state.fastModels.includes(slug);
    if (pendingAction || control.disabled) return;
    pendingAction = "set-model-fast";
    renderControls();
    control.setAttribute("aria-busy", "true");
    try {
      state.fastModels = invoke
        ? await invoke("set_model_fast", { slug, enabled })
        : enabled ? [...state.fastModels, slug] : state.fastModels.filter((model) => model !== slug);
      fastModelUpdateVersion += 1;
      modelCatalogActionMessage = `${slug} 的 Fast 模式已${enabled ? "开启" : "关闭"}，下一次请求生效。`;
    } catch (error) {
      modelCatalogActionMessage = `Fast 模式保存失败：${error instanceof Error ? error.message : String(error)}`;
    } finally {
      pendingAction = "";
      control.removeAttribute("aria-busy");
      renderState();
    }
  }
  */

  function cloneModel(model) {
    return JSON.parse(JSON.stringify(model || {}));
  }

  function modelEditorElement(selector) {
    return $("[data-model-editor]")?.querySelector?.(selector) || null;
  }

  const editorFieldSourceKeys = {
    slug: "slug",
    displayName: "displayName",
    description: "description",
    visibility: "visibility",
    "context-window": "contextWindow",
    "reasoning-effort": "defaultReasoningLevel",
    "model-effort": "supportedReasoningLevels",
  };

  function markEditorFieldTouched(target) {
    const key = target?.dataset?.modelField;
    const field = editorFieldSourceKeys[key] || key || (target?.dataset?.modelEffort ? "supportedReasoningLevels" : null);
    if (field) editorTouchedFields.add(field);
  }

  function defaultModelCapabilities() {
    return {
      ...DEFAULT_MODEL_CAPABILITIES,
      inputModalities: [...DEFAULT_MODEL_CAPABILITIES.inputModalities],
      experimentalSupportedTools: [...DEFAULT_MODEL_CAPABILITIES.experimentalSupportedTools],
      serviceTiers: DEFAULT_MODEL_CAPABILITIES.serviceTiers.map((tier) => ({ ...tier })),
    };
  }

  function createModelDraft() {
    return {
      slug: "",
      displayName: "",
      description: "",
      visibility: "list",
      priority: catalogModels().length + 1,
      contextWindow: MODEL_CONTEXT_DEFAULT,
      maxContextWindow: MODEL_CONTEXT_DEFAULT,
      effectiveContextWindowPercent: 95,
      autoCompactTokenLimit: Math.floor(MODEL_CONTEXT_DEFAULT * 0.9),
      truncationPolicy: "auto",
      inputModalities: ["text", "image"],
      supportedReasoningLevels: [{ effort: "low", description: "" }, { effort: "medium", description: "" }, { effort: "high", description: "" }, { effort: "xhigh", description: "" }],
      defaultReasoningLevel: "high",
      supportsReasoningSummaryParameter: false,
      defaultReasoningSummary: "none",
      ...defaultModelCapabilities(),
      supportedInApi: true,
      fieldSources: {
        slug: "用户",
        displayName: "用户",
        contextWindow: "模板",
        maxContextWindow: "模板",
        supportedReasoningLevels: "模板",
      },
      conflicts: [],
    };
  }

  function setEditorField(name, value) {
    const field = modelEditorElement('[data-model-field="' + name + '"]');
    if (!field) return;
    if (field.type === "checkbox") field.checked = Boolean(value);
    else field.value = value == null ? "" : String(value);
  }

  function keepsEditorCompactLimit() {
    if (editorMode !== "edit" || !editorOriginal) return false;
    const metadata = state.catalog?.metadata;
    const declared = metadata?.rootSourceType === "bundled_cli"
      && Object.hasOwn(metadata.rootFieldDigests?.[editorOriginal.slug] || {}, "auto_compact_token_limit");
    return declared || (editorOriginal.autoCompactTokenLimit == null
      && ["Codex 默认", "用户"].includes(editorOriginal.fieldSources?.autoCompactTokenLimit));
  }

  function editorContext() {
    const cap = codexContextLimit(modelEditorElement('[data-model-field="slug"]')?.value.trim());
    const value = Number(modelEditorElement('[data-model-field="context-window"]')?.value);
    const edited = editorTouchedFields.has("contextWindow");
    const minimum = contextMinimum(cap);
    const valid = Number.isInteger(value) && value >= minimum && (Number.isSafeInteger(value) || cap !== null);
    const current = edited ? (valid ? value : null) : editorDraft.contextWindow ?? null;
    const originalMax = edited ? current : editorDraft.maxContextWindow ?? null;
    const capped = cap !== null && (current > cap || originalMax > cap);
    const maximum = capped ? cap : originalMax;
    const context = current !== null && maximum >= minimum ? Math.min(current, maximum) : current;
    const derived = context === null ? null : Math.floor(context * 0.9);
    const previousLimit = editorDraft.autoCompactTokenLimit ?? null;
    const compact = keepsEditorCompactLimit() ? editorOriginal.autoCompactTokenLimit ?? null
      : edited ? derived
      : context !== current && previousLimit !== null ? Math.min(derived, previousLimit) : previousLimit;
    return { cap, capped, values: { contextWindow: context, maxContextWindow: maximum, autoCompactTokenLimit: compact } };
  }

  function renderEditorContextHint(newInput = false) {
    const field = modelEditorElement('[data-model-field="context-window"]');
    if (!field) return;
    const { cap, capped, values: { contextWindow, autoCompactTokenLimit } } = editorContext();
    const minimum = contextMinimum(cap);
    field.max = cap === null ? "" : String(cap);
    field.min = String(minimum);
    if (contextWindow !== null && Number(field.value) !== contextWindow) field.value = String(contextWindow);
    if (capped) editorCappedAt = cap;
    else if (newInput || editorCappedAt !== cap) editorCappedAt = null;
    const adjusted = editorCappedAt !== null;
    const help = modelEditorElement("#model-context-help");
    if (help) {
      let message = "单位：tokens。修改此值时，上下文窗口和最大上下文会一起更新。";
      if (cap !== null) {
        const max = numberFormatter.format(cap);
        message = adjusted ? `${contextWindow === cap ? "窗口" : "本地上限"}已调至 Codex 允许的最大值 ${max} tokens。点击「保存调整」应用。`
          : `Codex 最多允许 ${max} tokens。修改窗口会同时更新本地上限。`;
      }
      if (help.textContent !== message) help.textContent = message;
      help.dataset.adjusted = String(adjusted);
    }
    const save = modelEditorElement('[data-model-editor-action="save"]');
    if (save) save.textContent = adjusted ? "保存调整" : "保存";
    const hint = modelEditorElement("[data-model-compact-hint]");
    if (!hint) return;
    if (contextWindow === null) {
      hint.textContent = `请输入不小于 ${numberFormatter.format(minimum)} 的整数。`;
    } else {
      const threshold = autoCompactTokenLimit == null ? Math.floor(contextWindow * 0.9)
        : Math.min(autoCompactTokenLimit, Math.floor(contextWindow * 0.9));
      hint.textContent = "较早的对话内容约在 " + numberFormatter.format(threshold) + " tokens 时开始自动压缩。";
    }
  }

  function syncEditorReasoningOptions() {
    const options = modelEditorElement("[data-model-efforts]");
    const select = modelEditorElement('[data-model-field="reasoning-effort"]');
    if (!options || !select) return;
    const selected = Array.from(options.querySelectorAll?.("[data-model-effort]") || [])
      .filter((option) => option.checked)
      .map((option) => option.dataset.modelEffort);
    const preserved = (editorDraft?.supportedReasoningLevels || [])
      .map((level) => level.effort)
      .filter((effort) => effort && !MODEL_REASONING_OPTIONS.includes(effort));
    const values = [...selected, ...preserved];
    const current = select.value;
    select.innerHTML = values.length
      ? values.map((effort) => '<option value="' + escapeHtml(effort) + '">' + escapeHtml(effort) + "</option>").join("")
      : '<option value="">待确认</option>';
    select.value = values.includes(current) ? current : values[0] || "";
  }

  function renderEditorEffortOptions() {
    const container = modelEditorElement("[data-model-efforts]");
    if (!container) return;
    const selected = new Set((editorDraft?.supportedReasoningLevels || []).map((level) => level.effort));
    const custom = [...selected].filter((effort) => !MODEL_REASONING_OPTIONS.includes(effort));
    const options = MODEL_REASONING_OPTIONS.map((effort) => '<label><input type="checkbox" data-model-field="model-effort" data-model-effort="' + escapeHtml(effort) + '"' + (selected.has(effort) ? " checked" : "") + ' /> <span>' + escapeHtml(effort) + "</span></label>").join("");
    const preserved = custom.length ? '<small class="b-model-editor__preserved-efforts">已保留上游 effort：' + escapeHtml(custom.join("、")) + "</small>" : "";
    container.innerHTML = options + preserved;
  }

  function renderModelEditor() {
    if (!editorDraft) return;
    const saveButton = modelEditorElement('[data-model-editor-action="save"]');
    const undoButton = modelEditorElement('[data-model-editor-action="undo"]');
    if (saveButton) saveButton.disabled = false;
    if (undoButton) undoButton.disabled = false;
    setEditorField("slug", editorDraft.slug);
    setEditorField("displayName", editorDraft.displayName || editorDraft.slug);
    setEditorField("description", editorDraft.description || "");
    setEditorField("context-window", editorDraft.contextWindow);
    setEditorField("transport", policyModels()[editorDraft.slug] || "auto");
    renderEditorEffortOptions();
    syncEditorReasoningOptions();
    const slugField = modelEditorElement('[data-model-field="slug"]');
    if (slugField) slugField.readOnly = editorMode === "edit";
    const reasoning = modelEditorElement('[data-model-field="reasoning-effort"]');
    if (reasoning) {
      const levels = editorDraft.supportedReasoningLevels || [];
      reasoning.value = levels.some((level) => level.effort === editorDraft.defaultReasoningLevel)
        ? editorDraft.defaultReasoningLevel
        : reasoning.value;
    }
    ["slug", "displayName", "description", "contextWindow", "supportedReasoningLevels", "defaultReasoningLevel"].forEach((field) => {
      const source = modelEditorElement('[data-model-source-for="' + field + '"]');
      if (!source) return;
      const value = editorDraft.fieldSources?.[field] || "模板";
      source.textContent = "来源：" + value;
      source.dataset.source = value;
    });
    renderEditorContextHint();
  }

  function openModelDialog(dialog) {
    if (!dialog) return;
    dialog.hidden = false;
    if (dialog.showModal) dialog.showModal();
    else dialog.open = true;
  }

  function closeModelDialog(dialog) {
    if (!dialog) return;
    if (dialog === $("[data-model-editor]") && editorDraft) editorDraft = readModelEditor();
    if (dialog.open && dialog.close) dialog.close();
    dialog.hidden = true;
  }

  function upstreamCandidates() {
    const original = String(state.originalUpstream || "").trim();
    return [
      { value: AI_COVE_UPSTREAM, label: "固定 AI Cove" },
      ...(original && original !== AI_COVE_UPSTREAM
        ? [{ value: original, label: "接管前的原始 Codex 上游" }]
        : []),
    ];
  }

  function renderUpstreamDialog() {
    const candidates = $("[data-upstream-candidates]");
    if (!candidates) return;
    const markup = upstreamCandidates().map(({ value, label }) =>
      `<button class="c-upstream-candidate" type="button" data-upstream-candidate="${escapeHtml(value)}"><span>${escapeHtml(label)}</span><code>${escapeHtml(value)}</code></button>`,
    ).join("");
    if (markup === renderedUpstreamCandidateMarkup) return;
    candidates.innerHTML = markup;
    renderedUpstreamCandidateMarkup = markup;
  }

  function openUpstreamDialog(trigger = null) {
    const dialog = $("[data-upstream-dialog]");
    if (!dialog) return;
    upstreamClickTimes = [];
    upstreamDialogTrigger = trigger;
    const field = $("[data-upstream-field]");
    const error = $("[data-upstream-error]");
    const keyField = $("[data-upstream-key-field]");
    if (keyField) keyField.value = "";
    if (field) field.value = state.upstream === "—" ? "" : String(state.upstream || "");
    if (error) error.textContent = "";
    renderUpstreamDialog();
    dialog.hidden = false;
    if (dialog.showModal) dialog.showModal();
    else dialog.open = true;
    field?.focus?.();
    field?.select?.();
  }

  function closeUpstreamDialog({ restoreFocus = true } = {}) {
    const dialog = $("[data-upstream-dialog]");
    if (!dialog) return;
    if (dialog.open && dialog.close) dialog.close();
    dialog.hidden = true;
    if (restoreFocus) upstreamDialogTrigger?.focus?.();
    upstreamDialogTrigger = null;
  }

  async function saveUpstreamOverride() {
    if (pendingAction) return;
    const field = $("[data-upstream-field]");
    const error = $("[data-upstream-error]");
    const keyField = $("[data-upstream-key-field]");
    const value = String(field?.value || "").trim();
    const apiKey = String(keyField?.value || "").trim();
    if (!value) {
      if (error) error.textContent = "请输入上游地址。";
      return;
    }
    pendingAction = "save-upstream";
    const save = $("[data-action=\"save-upstream\"]");
    if (save) {
      save.disabled = true;
      save.textContent = "切换中…";
    }
    try {
      if (invoke) {
        applyStatus(await invoke("set_upstream_override", { upstream: value }));
        applyStatus(await invoke("set_api_key", { apiKey }));
      } else {
        applyPreviewAction("set_upstream_override", { upstream: value });
        applyPreviewAction("set_api_key", { apiKey });
      }
      closeUpstreamDialog();
    } catch (saveError) {
      if (error) error.textContent = saveError instanceof Error ? saveError.message : String(saveError);
      state.technicalDetail = saveError instanceof Error ? saveError.message : String(saveError);
    } finally {
      pendingAction = "";
      if (save) {
        save.disabled = false;
        save.textContent = "保存并切换";
      }
      renderState();
    }
  }

  function registerUpstreamClick(trigger, eventTime) {
    const now = typeof eventTime === "number" && Number.isFinite(eventTime) ? eventTime : Date.now();
    upstreamClickTimes = upstreamClickTimes.filter((timestamp) => now - timestamp <= UPSTREAM_TRIPLE_CLICK_WINDOW_MS);
    upstreamClickTimes.push(now);
    if (upstreamClickTimes.length >= 3) openUpstreamDialog(trigger);
  }

  function openModelEditor(model, mode, sourceSlug = "") {
    const draftKey = `${mode}:${sourceSlug || model?.slug || "new"}`;
    const reuseDraft = Boolean(editorDraft && editorDraftKey === draftKey);
    editorMode = mode;
    if (!reuseDraft) {
      editorCappedAt = null;
      editorOriginal = model ? cloneModel(model) : null;
      editorTouchedFields = new Set();
      editorDraft = cloneModel(model || createModelDraft());
      editorDraftKey = draftKey;
    }
    if (!editorDraft.fieldSources) editorDraft.fieldSources = {};
    const title = $("[data-model-editor] h2");
    if (title) title.textContent = mode === "copy" ? "复制模型" : mode === "edit" ? "编辑模型" : "添加模型";
    const summary = $("[data-model-editor-summary]");
    if (summary) summary.textContent = mode === "copy" ? "复制后模型 ID 可修改，原模型的传输策略和历史关联保持不变。" : "字段来源会随目录一起保留在 Turbo 元数据中。";
    renderModelEditor();
    const error = $("[data-model-editor-error]");
    if (error) error.textContent = "";
    openModelDialog($("[data-model-editor]"));
    modelEditorElement('[data-model-field="slug"]')?.focus?.();
  }

  function readModelEditor() {
    const read = (name) => modelEditorElement('[data-model-field="' + name + '"]');
    const slug = String(read("slug")?.value || "").trim();
    const selectedEfforts = Array.from(modelEditorElement("[data-model-efforts]")?.querySelectorAll?.("[data-model-effort]") || [])
      .filter((option) => option.checked)
      .map((option) => option.dataset.modelEffort)
      .filter(Boolean);
    const preservedEfforts = (editorDraft.supportedReasoningLevels || [])
      .map((level) => level.effort)
      .filter((effort) => effort && !MODEL_REASONING_OPTIONS.includes(effort));
    const pickedEfforts = [...selectedEfforts, ...preservedEfforts];
    const existingLevels = editorDraft.supportedReasoningLevels || [];
    const supportedReasoningLevels = existingLevels.length === pickedEfforts.length && existingLevels.every(l => pickedEfforts.includes(l.effort)) ? existingLevels : pickedEfforts
      .map((effort) => ({ effort, description: (editorDraft.supportedReasoningLevels || []).find((level) => level.effort === effort)?.description || "" }));
    const effort = String(read("reasoning-effort")?.value || "");
    const result = {
      ...editorDraft,
      slug,
      displayName: String(read("displayName")?.value || "").trim(),
      description: String(read("description")?.value || "").trim() || (editorMode === "edit" ? "" : `Codex 模型 ${slug}`),
      visibility: editorMode === "edit" ? editorOriginal?.visibility || "list" : "list",
      ...editorContext().values,
      defaultReasoningLevel: effort || null,
      supportedReasoningLevels,
    };
    result.fieldSources = { ...(editorDraft.fieldSources || {}) };
    const presentationFields = new Set(["slug", "displayName", "description", "visibility"]);
    const arrayFields = new Set(["inputModalities", "supportedReasoningLevels", "serviceTiers", "experimentalSupportedTools"]);
    ["slug", "displayName", "description", "contextWindow", "maxContextWindow", "supportedReasoningLevels", "defaultReasoningLevel", "inputModalities", "supportsSearchTool", "supportsParallelToolCalls", "supportsImageDetailOriginal", "toolMode", "experimentalSupportedTools", "serviceTiers", "defaultServiceTier", "useResponsesLite", "preferWebsockets", "baseInstructions", "minimalClientVersion"].forEach((field) => {
      const currentValue = result[field] ?? null;
      const originalValue = editorOriginal?.[field] ?? (arrayFields.has(field) ? [] : null);
      const changed = editorTouchedFields.has(field)
        || (field === "maxContextWindow" && editorTouchedFields.has("contextWindow"))
        || (editorOriginal && JSON.stringify(currentValue) !== JSON.stringify(originalValue));
      result.fieldSources[field] = changed
        ? "用户"
        : editorDraft.fieldSources?.[field]
          || (editorOriginal ? presentationFields.has(field) ? "用户" : "待确认" : "模板");
    });
    return result;
  }

  function validateModelEditor(model) {
    if (!model.slug) return "模型 ID 不能为空。";
    if (editorMode !== "edit" && catalogModels().some((candidate) => candidate.slug === model.slug)) return "模型 ID 已存在，请修改后再保存。";
    if (!model.displayName) return "显示名称不能为空。";
    const original = editorMode === "edit" ? catalogModels().find((candidate) => candidate.slug === editorDraft.slug) : null;
    const legacyPresentationOnly = original && !modelIsComplete(original) && model.maxContextWindow === null && model.contextWindow === null;
    if (legacyPresentationOnly) {
      const changedAdvancedField = ["contextWindow", "maxContextWindow", "supportedReasoningLevels", "defaultReasoningLevel"]
        .some((field) => editorTouchedFields.has(field));
      return changedAdvancedField ? "该旧目录尚未声明完整能力；请先补充上下文窗口后再修改能力字段。" : "";
    }
    const minimum = contextMinimum(codexContextLimit(model.slug));
    if (!Number.isSafeInteger(model.contextWindow) || model.contextWindow < minimum
      || !Number.isSafeInteger(model.maxContextWindow) || model.contextWindow > model.maxContextWindow)
      return `请输入不小于 ${numberFormatter.format(minimum)} 的上下文窗口整数。`;
    if (!model.supportedReasoningLevels?.length) return "请填写至少一个 reasoning effort（不支持推理时填写 none）。";
    if (model.defaultReasoningLevel && !model.supportedReasoningLevels.some((level) => level.effort === model.defaultReasoningLevel)) return "默认 reasoning effort 必须来自支持列表。";
    if (model.defaultServiceTier && !model.serviceTiers?.some((tier) => tier.id === model.defaultServiceTier)) return "默认服务层必须来自服务层列表。";
    if (editorMode !== "edit" && model.supportsReasoningSummaryParameter === false) model.defaultReasoningSummary = "none";
    return "";
  }

  function mergeSavedModelIntoListDraft(savedModels, previousDraft, previousStateModels) {
    if (catalogListSignature(previousDraft) === catalogListSignature(previousStateModels)) return null;
    const pending = new Map(previousDraft.map((model) => [model.slug, model]));
    const saved = new Map(savedModels.map((model) => [model.slug, model]));
    const result = previousDraft.map((model) => {
      const next = saved.get(model.slug);
      return next ? { ...next, visibility: model.visibility, priority: model.priority } : null;
    }).filter(Boolean);
    savedModels.forEach((model) => {
      if (!pending.has(model.slug)) result.push(model);
    });
    return result;
  }

  function mergeSavedPolicyIntoDraft(savedPolicy, previousDraft, previousPolicy) {
    if (!previousDraft || policySignature(previousPolicy) === policySignature({ ...previousPolicy, models: previousDraft })) return null;
    const result = {};
    const slugs = new Set([...Object.keys(savedPolicy?.models || {}), ...Object.keys(previousDraft)]);
    slugs.forEach((slug) => {
      if (Object.hasOwn(previousDraft, slug)) result[slug] = previousDraft[slug];
      else if (Object.hasOwn(savedPolicy?.models || {}, slug)) result[slug] = savedPolicy.models[slug];
    });
    return result;
  }

  async function persistModelEntry(model, transport) {
    const previousDraft = catalogDraft || [];
    const previousStateModels = state.catalog?.models || [];
    const previousPolicyDraft = modelPolicyDraft;
    const previousPolicy = { defaultTransport: state.modelPolicy?.defaultTransport || "auto", models: { ...(state.modelPolicy?.models || {}) } };
    const source = editorMode === "edit" ? previousStateModels.find((candidate) => candidate.slug === editorOriginal?.slug) : null;
    const persisted = { ...model, visibility: source?.visibility || "list", priority: source?.priority || Math.max(0, ...previousStateModels.map((candidate) => Number(candidate.priority) || 0)) + 1 };
    const legacyPresentationOnly = Boolean(source && !modelIsComplete(source) && !modelIsComplete(persisted));
    const nextPolicyModels = { ...policyModels() };
    if (transport === "http") nextPolicyModels[persisted.slug] = "http";
    else delete nextPolicyModels[persisted.slug];
    const policyUpdate = { defaultTransport: state.modelPolicy?.defaultTransport || "auto", models: nextPolicyModels };
    if (invoke) {
      if (legacyPresentationOnly) {
        state.catalog = await invoke("update_model_catalog", {
          updates: [{ slug: persisted.slug, displayName: persisted.displayName, description: persisted.description }],
          expectedRevision: state.catalog.revision,
        });
        if (policySignature(policyUpdate) !== policySignature(state.modelPolicy)) {
          state.modelPolicy = await invoke("update_model_policy", { update: policyUpdate });
        }
      } else {
        const models = previousStateModels
          .filter((candidate) => candidate.slug !== persisted.slug && modelIsComplete(candidate))
          .concat(persisted);
        const saved = await invoke("save_model_settings", { models, expectedRevision: state.catalog.revision, policy: policyUpdate });
        if (saved?.catalog) state.catalog = saved.catalog;
        state.modelPolicy = saved.modelPolicy || state.modelPolicy;
        if (saved?.error) {
          state.catalog = { ...state.catalog, state: saved.partialFailure ? "error" : state.catalog.state };
          throw new Error(saved.error);
        }
      }
    } else {
      const models = legacyPresentationOnly
        ? previousStateModels.map((candidate) => candidate.slug === persisted.slug ? { ...candidate, displayName: persisted.displayName, description: persisted.description } : candidate)
        : [...previousStateModels.filter((candidate) => candidate.slug !== persisted.slug), persisted]
          .sort((left, right) => (Number(left.priority) || 0) - (Number(right.priority) || 0));
      state.catalog = { ...state.catalog, models, restartRequired: true, loaded: false, requestVerified: false, state: "owned" };
      state.modelPolicy = { ...state.modelPolicy, models: nextPolicyModels };
    }
    catalogDraft = mergeSavedModelIntoListDraft(state.catalog.models, previousDraft, previousStateModels);
    modelPolicyDraft = mergeSavedPolicyIntoDraft(state.modelPolicy, previousPolicyDraft, previousPolicy);
  }

  async function deleteModelEntry(slug) {
    const models = catalogModels();
    const target = models.find((model) => model.slug === slug);
    if (!target) return;
    if (modelRootPresence(target) === "present") {
      modelCatalogActionMessage = ROOT_MODEL_PROTECTED_LABEL;
      renderModelCatalog(true);
      return;
    }
    if (models.length <= 1) {
      modelCatalogActionMessage = "至少保留一个模型候选，无法删除最后一项。";
      renderModelCatalog(true);
      return;
    }
    const nextModels = models
      .filter((model) => model.slug !== slug)
      .map((model, priority) => ({ ...model, priority: priority + 1 }));
    const nextPolicy = { defaultTransport: state.modelPolicy?.defaultTransport || "auto", models: { ...policyModels() } };
    delete nextPolicy.models[slug];
    pendingAction = "delete-model";
    modelCatalogActionMessage = "";
    renderControls();
    try {
      if (invoke) {
        const saved = await invoke("save_model_settings", { models: nextModels, expectedRevision: state.catalog.revision, policy: nextPolicy, removeSlugs: [slug] });
        if (saved?.catalog) state.catalog = saved.catalog;
        state.modelPolicy = saved?.modelPolicy || state.modelPolicy;
        if (saved?.error) throw new Error(saved.error);
      } else {
        state.catalog = { ...state.catalog, models: nextModels, restartRequired: true, loaded: false, requestVerified: false, state: "owned" };
        state.modelPolicy = nextPolicy;
      }
      catalogDraft = null;
      modelPolicyDraft = null;
      renderedModelCatalogMarkup = "";
      modelCatalogActionMessage = "";
    } catch (error) {
      state.catalog = { ...state.catalog, state: "error" };
      state.technicalDetail = error instanceof Error ? error.message : String(error);
    } finally {
      pendingAction = "";
      renderState();
    }
  }

  async function saveModelEditor() {
    renderEditorContextHint();
    const model = readModelEditor();
    const error = $("[data-model-editor-error]");
    const validation = validateModelEditor(model);
    if (validation) {
      if (error) error.textContent = validation;
      return;
    }
    const transport = modelEditorElement('[data-model-field="transport"]')?.value;
    pendingAction = "save-model-editor";
    renderControls();
    const saveButton = modelEditorElement('[data-model-editor-action="save"]');
    const undoButton = modelEditorElement('[data-model-editor-action="undo"]');
    if (saveButton) saveButton.disabled = true;
    if (undoButton) undoButton.disabled = true;
    try {
      await persistModelEntry(model, transport);
    } catch (saveError) {
      if (error) error.textContent = saveError instanceof Error ? saveError.message : String(saveError);
      state.technicalDetail = saveError instanceof Error ? saveError.message : String(saveError);
      return;
    } finally {
      pendingAction = "";
      if (saveButton) saveButton.disabled = false;
      if (undoButton) undoButton.disabled = false;
      renderControls();
    }
    closeModelDialog($("[data-model-editor]"));
    editorDraft = null;
    editorOriginal = null;
    editorTouchedFields = new Set();
    editorDraftKey = "";
    renderedModelCatalogMarkup = "";
    renderState();
  }

  function undoModelEditor() {
    editorCappedAt = null;
    editorDraft = cloneModel(editorOriginal || createModelDraft());
    editorTouchedFields = new Set();
    renderModelEditor();
    const error = $("[data-model-editor-error]");
    if (error) error.textContent = "";
  }

  function renderDiscoveredModels() {
    const list = $("[data-model-discovery-list]");
    if (!list) return;
    const existing = new Map(catalogModels().map((model) => [model.slug, model]));
    const query = discoveryQuery.trim().toLowerCase();
    const filtered = query
      ? discoveredModels.filter((model) =>
          (model.slug && model.slug.toLowerCase().includes(query)) ||
          (model.displayName && model.displayName.toLowerCase().includes(query))
        )
      : discoveredModels;
    list.innerHTML = discoveredModels.length
      ? (filtered.length
        ? filtered.map((model) => {
          const current = existing.get(model.slug);
          const conflict = current?.maxContextWindow && model.maxContextWindow && current.maxContextWindow !== model.maxContextWindow;
          const status = conflict ? "上下文上限冲突" : current ? "已在目录" : "可导入";
          const action = current
            ? '<button type="button" disabled data-existing="true" aria-label="' + escapeHtml(model.slug) + ' 已存在">已存在</button>'
            : '<button type="button" data-model-import="' + escapeHtml(model.slug) + '" data-existing="false">导入</button>';
          return '<article class="b-model-discovery__item"><strong>' + escapeHtml(model.displayName || model.slug) + '</strong><code>' + escapeHtml(model.slug) + '</code><small>' + escapeHtml(modelIsComplete(model) ? modelContextLabel(model) + " · " + modelReasoningLabel(model) : "能力待确认") + '</small><span data-existing="' + String(Boolean(current)) + '" data-conflict="' + String(Boolean(conflict)) + '">' + status + '</span>' + action + '</article>';
        }).join("")
        : '<p class="b-model-catalog__message">未找到匹配的模型。</p>')
      : '<p class="b-model-catalog__message">尚未发现模型。</p>';
    const summary = $("[data-model-discovery-summary]");
    if (summary) {
      summary.textContent = query
        ? `匹配 ${filtered.length} / ${discoveredModels.length} 个模型 · 当前密钥可用 · API Key 不会进入界面或目录`
        : `${discoveredModels.length} 个模型 · 当前密钥可用 · API Key 不会进入界面或目录`;
    }
    const importAll = $("[data-action=\"import-all-models\"]");
    const importablePool = query ? filtered : discoveredModels;
    const importableCount = importablePool.filter((model) => !existing.has(model.slug)).length;
    if (importAll) {
      importAll.disabled = importableCount === 0;
      importAll.setAttribute("aria-disabled", String(importableCount === 0));
      importAll.textContent = importableCount ? `导入全部新模型（${importableCount}）` : "全部已在目录";
    }
  }

  function normalizeDiscoveredModel(model) {
    const normalized = cloneModel(model);
    const maximum = Number(normalized.maxContextWindow);
    const current = Number(normalized.contextWindow);
    const hasValidMax = Number.isFinite(maximum) && maximum >= MODEL_CONTEXT_MIN;
    const hasValidCurrent = Number.isFinite(current) && current >= MODEL_CONTEXT_MIN;
    normalized.maxContextWindow = hasValidMax ? maximum : MODEL_CONTEXT_DEFAULT;
    normalized.contextWindow = hasValidCurrent
      ? Math.min(current, normalized.maxContextWindow)
      : Math.min(MODEL_CONTEXT_DEFAULT, normalized.maxContextWindow);
    normalized.effectiveContextWindowPercent = normalized.effectiveContextWindowPercent ?? 95;
    normalized.autoCompactTokenLimit = Math.floor(normalized.contextWindow * 0.9);
    normalized.truncationPolicy = normalized.truncationPolicy || "auto";
    const modalitiesFromUpstream = normalized.fieldSources?.inputModalities === "上游" && normalized.inputModalities?.length;
    normalized.inputModalities = modalitiesFromUpstream
      ? [...normalized.inputModalities]
      : [...DEFAULT_MODEL_CAPABILITIES.inputModalities];
    const defaultEfforts = [
      { effort: "low", description: "" },
      { effort: "medium", description: "" },
      { effort: "high", description: "" },
      { effort: "xhigh", description: "" },
    ];
    const hasLevels = Boolean(normalized.supportedReasoningLevels?.length);
    normalized.supportedReasoningLevels = hasLevels
      ? normalized.supportedReasoningLevels.map((level) => ({ ...level }))
      : defaultEfforts;
    normalized.defaultReasoningLevel = normalized.supportedReasoningLevels.some((level) => level.effort === normalized.defaultReasoningLevel)
      ? normalized.defaultReasoningLevel
      : (normalized.supportedReasoningLevels.some((level) => level.effort === "high") ? "high" : (normalized.supportedReasoningLevels[0]?.effort || "high"));
    normalized.supportsReasoningSummaryParameter = Boolean(normalized.supportsReasoningSummaryParameter);
    normalized.defaultReasoningSummary = normalized.supportsReasoningSummaryParameter ? normalized.defaultReasoningSummary || "none" : "none";
    normalized.serviceTiers = normalized.serviceTiers?.map((tier) => ({ ...tier })) || [];
    normalized.defaultServiceTier = normalized.serviceTiers.some((tier) => tier.id === normalized.defaultServiceTier) ? normalized.defaultServiceTier : null;
    normalized.useResponsesLite = Boolean(normalized.useResponsesLite);
    normalized.preferWebsockets = Boolean(normalized.preferWebsockets);
    normalized.supportsImageDetailOriginal = Boolean(normalized.supportsImageDetailOriginal);
    normalized.supportsSearchTool = Boolean(normalized.supportsSearchTool);
    normalized.supportsParallelToolCalls = Boolean(normalized.supportsParallelToolCalls);
    normalized.experimentalSupportedTools = normalized.experimentalSupportedTools || [];
    normalized.fieldSources = {
      ...(normalized.fieldSources || {}),
      contextWindow: hasValidCurrent && normalized.fieldSources?.contextWindow && normalized.fieldSources.contextWindow !== "待确认" ? normalized.fieldSources.contextWindow : "模板",
      maxContextWindow: hasValidMax && normalized.fieldSources?.maxContextWindow && normalized.fieldSources.maxContextWindow !== "待确认" ? normalized.fieldSources.maxContextWindow : "模板",
      supportedReasoningLevels: hasLevels && normalized.fieldSources?.supportedReasoningLevels && normalized.fieldSources.supportedReasoningLevels !== "待确认" ? normalized.fieldSources.supportedReasoningLevels : "模板",
      defaultReasoningLevel: normalized.fieldSources?.defaultReasoningLevel && normalized.fieldSources.defaultReasoningLevel !== "待确认" ? normalized.fieldSources.defaultReasoningLevel : "模板",
      inputModalities: modalitiesFromUpstream ? "上游" : "模板",
    };
    return normalized;
  }

  async function importDiscoveredModel(slug) {
    const models = catalogModels();
    if (models.some((model) => model.slug === slug)) return false;
    const model = discoveredModels.find((candidate) => candidate.slug === slug);
    if (!model) return false;
    pendingAction = "import-model";
    renderControls();
    try {
      await persistDiscoveredModels([model]);
      closeModelDialog($("[data-model-discovery]"));
    } catch (error) {
      state.catalog = { ...state.catalog, state: "error" };
      state.configMessage = "模型导入未完成，请重试。";
      state.technicalDetail = error instanceof Error ? error.message : String(error);
    } finally {
      pendingAction = "";
      renderedModelCatalogMarkup = "";
      renderState();
    }
    return true;
  }

  async function persistDiscoveredModels(discovered) {
    const previousDraft = catalogDraft || [];
    const previousStateModels = state.catalog?.models || [];
    const nextPriority = Math.max(0, ...previousStateModels.map((candidate) => Number(candidate.priority) || 0)) + 1;
    const imported = discovered.map((model, index) => ({ ...normalizeDiscoveredModel(model), visibility: "list", priority: nextPriority + index }));
    const completeImported = imported.filter(modelIsComplete);
    const incompleteImported = imported.filter((model) => !modelIsComplete(model));
    const models = previousStateModels.filter(modelIsComplete).concat(completeImported);
    const policy = { defaultTransport: state.modelPolicy?.defaultTransport || "auto", models: { ...(state.modelPolicy?.models || {}) } };
    if (invoke && completeImported.length) {
      const saved = await invoke("save_model_settings", { models, expectedRevision: state.catalog.revision, policy });
      if (saved?.catalog) state.catalog = saved.catalog;
      state.modelPolicy = saved.modelPolicy || state.modelPolicy;
      if (saved?.error) {
        state.catalog = { ...state.catalog, state: saved.partialFailure ? "error" : state.catalog.state };
        throw new Error(saved.error);
      }
    } else if (!invoke) {
      state.catalog = { ...state.catalog, models: [...previousStateModels, ...imported], restartRequired: true, loaded: false, requestVerified: false, state: "owned" };
      state.modelPolicy = { ...state.modelPolicy, models: policy.models };
    }
    const merged = mergeSavedModelIntoListDraft(state.catalog.models, previousDraft, previousStateModels) || state.catalog.models.map(cloneModel);
    catalogDraft = [...merged, ...incompleteImported];
  }

  async function importDiscoveredModels() {
    const models = catalogModels();
    const existing = new Set(models.map((model) => model.slug));
    const query = discoveryQuery.trim().toLowerCase();
    const pool = query
      ? discoveredModels.filter((model) =>
          (model.slug && model.slug.toLowerCase().includes(query)) ||
          (model.displayName && model.displayName.toLowerCase().includes(query))
        )
      : discoveredModels;
    const importable = pool.filter((model) => !existing.has(model.slug));
    pendingAction = "import-all-models";
    renderControls();
    try {
      await persistDiscoveredModels(importable);
      closeModelDialog($("[data-model-discovery]"));
    } catch (error) {
      state.catalog = { ...state.catalog, state: "error" };
      state.configMessage = "批量导入未完成，请重试。";
      state.technicalDetail = error instanceof Error ? error.message : String(error);
    } finally {
      pendingAction = "";
      renderedModelCatalogMarkup = "";
      renderState();
    }
  }

  function renderState(options = {}) {
    document.body.dataset.serviceHealthy = String(Boolean(state.serviceHealthy));
    const noWebsocketModels = noUpstreamWebsocketModels();
    all("[data-state]").forEach((target) => {
      const key = target.dataset.state;
      target.textContent = formatState(key, noWebsocketModels);
      const status = statusFor(key);
      if (status) target.dataset.status = status;
    });
    renderUpstreamMarker();
    renderUpstreamDialog();
    renderUpdateCurrentMark();
    const updateProgress = Math.max(0, Math.min(100, Number(state.updateProgress) || 0));
    all("[data-state-progress]").forEach((target) => {
      target.style.setProperty("--progress", String(updateProgress / 100));
    });
    all('[role="progressbar"]').forEach((target) => {
      target.setAttribute("aria-valuenow", String(updateProgress));
    });
    const count = activationVerifiedCount();
    all("[data-strands]").forEach((strands) => {
      strands.dataset.count = String(count);
      strands.setAttribute("aria-label", `${count}/5 项已验证`);
    });
    window.TurboStrands?.setCount(count);
    renderVisibility(noWebsocketModels);
    const websocketHint = $("#websocket-no-models-tooltip");
    const websocketHintText = state.compressionEnabled ? "请求会自动走压缩 HTTP 模式" : "请求会自动走 HTTP 模式";
    if (websocketHint && websocketHint.textContent !== websocketHintText) websocketHint.textContent = websocketHintText;
    renderLiveRecovery();
    renderControls();
    renderUpdateBubble();
    renderConfigView();
    renderModelCatalog();
    if (state.tab === "live" && statusHydrated) renderLiveStream(options);
    if (state.tab === "statistics") renderStatistics();
    if (capabilityRefreshPending && !pendingAction && !refreshing) void refreshStatus();
  }

  function renderTab(options = {}) {
    document.body.dataset.activeTab = state.tab;
    all("[data-tab]").forEach((tab) => {
      const active = tab.dataset.tab === state.tab;
      tab.setAttribute("aria-selected", String(active));
      tab.tabIndex = active ? 0 : -1;
      if (active && options.focus) tab.focus();
    });
    const previousIndex = TABS.indexOf(options.previousTab);
    const nextIndex = TABS.indexOf(state.tab);
    const direction = previousIndex < 0 || previousIndex === nextIndex ? 0 : Math.sign(nextIndex - previousIndex);
    all("[data-panel]").forEach((panel) => {
      const active = panel.dataset.panel === state.tab;
      const motionTarget = panel.dataset.panel === "live" ? panel.querySelector?.(".c-console") || panel : panel;
      if (!active) {
        cancelMotion(motionTarget);
        panel.hidden = true;
        return;
      }
      panel.hidden = false;
      if (direction) {
        playMotion(motionTarget, [
          { opacity: 0.94, transform: `translate3d(${direction * motion.shiftPx}px, 0, 0)`, filter: `blur(${motion.blurPx}px)` },
          { opacity: 1, transform: "translate3d(0, 0, 0)", filter: "blur(0)" },
        ], motion.pageMs);
      }
    });
  }

  function renderConfigView(options = {}) {
    document.body.dataset.configView = state.configView;
    all("[data-config-view]").forEach((tab) => {
      const active = tab.dataset.configView === state.configView;
      tab.setAttribute("aria-selected", String(active));
      tab.tabIndex = active ? 0 : -1;
      if (active && options.focus) tab.focus();
    });
    all("[data-config-view-panel]").forEach((panel) => {
      panel.hidden = panel.dataset.configViewPanel !== state.configView;
    });
  }

  function selectConfigView(view, options = {}) {
    if (!CONFIG_VIEWS.includes(view)) return;
    state.configView = view;
    renderConfigView(options);
    if (options.updateUrl !== false) updateUrl();
    syncSkillsActivation();
  }

  function selectTab(tab, options = {}) {
    if (!TABS.includes(tab)) return;
    if (tab !== "live") closeConnectionHoverCard();
    const tabChanged = tab !== state.tab;
    const previousTab = state.tab;
    state.tab = tab;
    renderTab({ ...options, previousTab });
    if (tab === "live") renderLiveStream({ animateNew: false });
    if (tab === "statistics") renderStatistics();
    if (options.updateUrl !== false) updateUrl();
    if (tabChanged) startStatusPolling();
    syncSkillsActivation();
  }

  function bindCapabilityEvents() {
    const listen = window.__TAURI__?.event?.listen;
    if (!listen) return;
    window.addEventListener("pagehide", () => {
      capabilityListenerClosed = true;
      capabilityRefreshPending = false;
      capabilityUnlisten?.();
      capabilityUnlisten = null;
    }, { once: true });
    Promise.resolve().then(() => listen("turbo-capabilities-changed", () => {
      if (capabilityListenerClosed) return;
      capabilityRefreshPending = true;
      void refreshStatus();
    })).then((unlisten) => {
      if (capabilityListenerClosed) unlisten();
      else {
        capabilityUnlisten = unlisten;
        // Close the initial-read/listener-registration gap without another timer.
        capabilityRefreshPending = true;
        void refreshStatus();
      }
    }).catch(() => { /* Existing status polling remains the fallback if events are unavailable. */ });
  }

  function statusRefreshMs() {
    return state.tab === "live" ? 1_000 : 5_000;
  }

  function startStatusPolling() {
    if (statusTimer != null) window.clearInterval?.(statusTimer);
    statusTimer = invoke && !document.hidden
      ? window.setInterval(refreshStatus, statusRefreshMs())
      : null;
  }

  function escapeHtml(value) {
    return String(value)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;")
      .replaceAll("'", "&#39;");
  }

  let activeNetworkTooltip = null;

  function restoreNetworkTooltip() {
    if (!activeNetworkTooltip) return;
    const { trigger, tooltip } = activeNetworkTooltip;
    trigger?.removeAttribute?.("data-tooltip-open");
    tooltip?.classList?.remove?.("is-visible");
    if (trigger?.parentElement) trigger.parentElement.appendChild(tooltip);
    else tooltip?.remove?.();
    activeNetworkTooltip = null;
  }

  function openNetworkTooltip(trigger) {
    const tooltip = document.getElementById?.(trigger.getAttribute?.("aria-describedby"));
    if (!tooltip) return;
    if (activeNetworkTooltip?.trigger !== trigger) restoreNetworkTooltip();
    if (tooltip.parentElement !== document.body) document.body?.appendChild?.(tooltip);
    trigger.setAttribute?.("data-tooltip-open", "true");
    tooltip.classList?.add?.("is-visible");
    activeNetworkTooltip = { trigger, tooltip };
    positionNetworkTooltip(trigger);
  }

  function closeNetworkTooltip(trigger) {
    if (!activeNetworkTooltip || (trigger && activeNetworkTooltip.trigger !== trigger)) return;
    restoreNetworkTooltip();
  }

  function positionNetworkTooltip(trigger) {
    const tooltip = document.getElementById?.(trigger.getAttribute?.("aria-describedby"));
    if (!tooltip) return;
    const triggerBounds = trigger.getBoundingClientRect();
    const tooltipBounds = tooltip.getBoundingClientRect();
    const viewportMargin = 16;
    const topBoundary = 70;
    const gap = tooltip.matches?.(".c-request-detail") || tooltip.id === "websocket-no-models-tooltip" ? 0 : 9;
    const width = Math.min(tooltipBounds.width, window.innerWidth - viewportMargin * 2);
    const left = Math.max(viewportMargin, Math.min(triggerBounds.right - width, window.innerWidth - width - viewportMargin));
    const viewportHeight = window.innerHeight || document.documentElement?.clientHeight || 720;
    const preferredTop = triggerBounds.top - tooltipBounds.height - gap;
    const belowTop = triggerBounds.bottom + gap;
    const top = preferredTop >= topBoundary
      ? preferredTop
      : belowTop + tooltipBounds.height <= viewportHeight - viewportMargin
        ? belowTop
        : Math.max(viewportMargin, viewportHeight - tooltipBounds.height - viewportMargin);
    tooltip.style.setProperty("--c-network-tooltip-left", `${left}px`);
    tooltip.style.setProperty("--c-network-tooltip-top", `${top}px`);
  }

  let activeConnectionHoverCard = null;

  function closeConnectionHoverCard() {
    if (!activeConnectionHoverCard) return;
    document.body?.removeAttribute?.("data-connection-hover-card");
    activeConnectionHoverCard.card?.remove?.();
    activeConnectionHoverCard = null;
  }

  function positionConnectionHoverCard() {
    const active = activeConnectionHoverCard;
    if (!active) return;
    if (!active.trigger?.parentElement || !active.card?.parentElement) {
      closeConnectionHoverCard();
      return;
    }
    const triggerBounds = active.trigger.getBoundingClientRect();
    const cardBounds = active.card.getBoundingClientRect();
    const viewportMargin = 8;
    const viewportWidth = Number(window.innerWidth) || document.documentElement?.clientWidth || 0;
    const left = Math.max(viewportMargin, Math.min(triggerBounds.left, viewportWidth - cardBounds.width - viewportMargin));
    const top = Math.max(viewportMargin, triggerBounds.top - cardBounds.height - 7);
    active.card.style.setProperty("--c-hover-card-left", `${left}px`);
    active.card.style.setProperty("--c-hover-card-top", `${top}px`);
  }

  function syncConnectionHoverCard() {
    const active = activeConnectionHoverCard;
    if (!active) return;
    const source = active.trigger.querySelector?.(".c-hover-card");
    if (!source) {
      closeConnectionHoverCard();
      return;
    }
    active.card.innerHTML = source.innerHTML;
    positionConnectionHoverCard();
  }

  function openConnectionHoverCard(trigger) {
    const source = trigger.querySelector?.(".c-hover-card");
    if (!source || !document.body) return;
    if (activeConnectionHoverCard?.trigger === trigger) {
      positionConnectionHoverCard();
      return;
    }
    closeConnectionHoverCard();
    const card = source.cloneNode?.(true);
    if (!card) return;
    card.classList?.add?.("c-hover-card--portal");
    document.body.appendChild(card);
    document.body.setAttribute("data-connection-hover-card", "true");
    activeConnectionHoverCard = { trigger, card };
    positionConnectionHoverCard();
    const reveal = () => {
      if (activeConnectionHoverCard?.card === card) card.classList?.add?.("is-visible");
    };
    if (typeof window.requestAnimationFrame === "function") window.requestAnimationFrame(reveal);
    else reveal();
  }

  function closeConnectionHoverCardFor(trigger) {
    if (!activeConnectionHoverCard || (trigger && activeConnectionHoverCard.trigger !== trigger)) return;
    closeConnectionHoverCard();
  }

  function normalizeConnectionSnapshot(snapshot) {
    const prewarm = Math.max(0, Number(snapshot?.prewarm) || 0);
    const boundThreads = Array.isArray(snapshot?.boundThreads) ? snapshot.boundThreads : [];
    const currentConnections = Number(snapshot?.currentConnections);
    return {
      currentConnections: Number.isFinite(currentConnections)
        ? Math.max(0, currentConnections)
        : prewarm + boundThreads.length,
      prewarm,
      boundThreads,
      transitions: Array.isArray(snapshot?.transitions) ? snapshot.transitions : [],
      recentClosed: Array.isArray(snapshot?.recentClosed) ? snapshot.recentClosed : [],
    };
  }

  function connectionIcon(status) {
    return `<i class="c-ws-icon" data-connection-state="${escapeHtml(status)}" aria-hidden="true"></i>`;
  }

  function sessionIcon(status, isSubagent = false) {
    const branch = isSubagent
      ? '<circle class="c-session-icon__badge" cx="10.75" cy="3.25" r="2.35" /><path class="c-session-icon__branch" d="M9.75 2.4v1.65h2m0 0V5.1" />'
      : "";
    const kind = isSubagent ? "subagent" : "primary";
    return `<svg class="c-session-icon" data-connection-state="${escapeHtml(status)}" data-session-kind="${kind}" viewBox="0 0 14 14" aria-hidden="true"><path d="M3 1.75h8a2 2 0 0 1 2 2v4.5a2 2 0 0 1-2 2H7l-3.25 2v-2H3a2 2 0 0 1-2-2v-4.5a2 2 0 0 1 2-2Z" />${branch}</svg>`;
  }

  function connectionThreadId(item) {
    return String(item?.threadId || item?.thread_id || "").trim();
  }

  function observedConnectionId(item) {
    return String(item?.connectionId || item?.id || "").trim();
  }

  function reconcileConnectionNumbers(snapshot, recentClosed) {
    let changed = false;
    const items = [...snapshot.boundThreads, ...snapshot.transitions, ...recentClosed];
    const visibleThreadIds = [];
    const visibleThreads = new Set();
    const requestConnections = new Map();
    for (const request of displayedRequests) {
      const threadId = connectionThreadId(request);
      if (!threadId) continue;
      if (!requestConnections.has(threadId)) requestConnections.set(threadId, new Set());
      const connectionId = request.connectionId ?? request.connection_id;
      if (connectionId) requestConnections.get(threadId).add(observedConnectionKey(connectionId));
    }
    items.forEach((item) => {
      const threadId = connectionThreadId(item);
      if (!threadId || visibleThreads.has(threadId)) return;
      visibleThreads.add(threadId);
      visibleThreadIds.push(threadId);
    });

    Array.from(sessionNumbers.keys()).forEach((threadId) => {
      if (visibleThreads.has(threadId) || requestConnections.has(threadId)) return;
      sessionNumbers.delete(threadId);
      connectionNumbers.delete(threadId);
      changed = true;
    });

    const usedSessionNumbers = new Set(sessionNumbers.values());
    visibleThreadIds.forEach((threadId) => {
      if (sessionNumbers.has(threadId)) return;
      let number = 1;
      while (usedSessionNumbers.has(number)) number += 1;
      sessionNumbers.set(threadId, number);
      usedSessionNumbers.add(number);
      changed = true;
    });

    const visibleConnections = new Map();
    items.forEach((item) => {
      const threadId = connectionThreadId(item);
      const connectionId = observedConnectionId(item);
      if (!threadId || !connectionId) return;
      if (!visibleConnections.has(threadId)) visibleConnections.set(threadId, new Set());
      visibleConnections.get(threadId).add(connectionId);
      let numbers = connectionNumbers.get(threadId);
      if (!numbers) {
        numbers = { next: 1, byId: new Map() };
        connectionNumbers.set(threadId, numbers);
        changed = true;
      }
      if (!numbers.byId.has(connectionId)) {
        numbers.byId.set(connectionId, numbers.next);
        numbers.next += 1;
        changed = true;
      }
    });
    for (const [threadId, { byId }] of connectionNumbers) {
      const visible = visibleConnections.get(threadId);
      const requested = requestConnections.get(threadId);
      for (const id of byId.keys()) {
        if (visible?.has(id) || requested?.has(observedConnectionKey(id))) continue;
        byId.delete(id);
        changed = true;
      }
    }
    return changed;
  }

  function sessionName(threadId) {
    return `会话 ${String(sessionNumbers.get(threadId) || 0).padStart(2, "0")}`;
  }

  function sessionTitle(threadId) {
    if (!invoke) return "Preview 会话";
    return sessionInfos.get(threadId)?.name || "-";
  }

  function sessionModel(threadId) {
    const info = sessionInfos.get(threadId);
    if (info?.model) return info.model;
    const matching = displayedRequests.filter((req) => String(req?.threadId || req?.thread_id || "").trim() === threadId);
    for (let index = matching.length - 1; index >= 0; index -= 1) {
      const model = matching[index]?.model || matching[index]?.modelSlug;
      if (model && model !== "—") return model;
    }
    return "-";
  }

  function sessionIdentityDetails(threadId) {
    const info = sessionInfos.get(threadId);
    const details = info?.isSubagent
      ? [["所属父会话", info.parentName || "-"], ["会话名称", sessionTitle(threadId)], ["会话类型", "子会话"]]
      : [["会话名称", sessionTitle(threadId)]];
    details.push(["模型", sessionModel(threadId)]);
    details.push(["会话 ID", threadId]);
    return details;
  }

  function normalizeSessionInfo(info) {
    return info && typeof info === "object" ? {
      name: String(info.name || "").trim(),
      parentName: String(info.parentName || "").trim(),
      isSubagent: Boolean(info.isSubagent),
      model: String(info.model || "").trim(),
    } : null;
  }

  function applySessionNames(sessionNames) {
    if (!sessionNames || typeof sessionNames !== "object") return;
    const receivedThreadIds = new Set(Object.keys(sessionNames));
    for (const threadId of sessionInfos.keys()) {
      if (!receivedThreadIds.has(threadId)) sessionInfos.delete(threadId);
    }
    Object.entries(sessionNames).forEach(([threadId, value]) => {
      const next = normalizeSessionInfo(value);
      const previous = sessionInfos.get(threadId);
      if (JSON.stringify(previous) === JSON.stringify(next) && sessionInfos.has(threadId)) return;
      sessionInfos.set(threadId, next);
      refreshRequestDetailRows(threadId);
    });
  }

  function connectionShortName(threadId, connectionId) {
    const number = connectionNumbers.get(threadId)?.byId.get(connectionId) || 0;
    return String(number).padStart(2, "0");
  }

  function connectionName(threadId, connectionId) {
    return `连接 ${connectionShortName(threadId, connectionId)}`;
  }

  function groupConnectionsByThread(items) {
    const groups = new Map();
    items.forEach((item) => {
      const threadId = connectionThreadId(item);
      if (!threadId) return;
      if (!groups.has(threadId)) groups.set(threadId, { threadId, items: [] });
      groups.get(threadId).items.push(item);
    });
    return Array.from(groups.values()).sort(
      (left, right) => sessionNumbers.get(left.threadId) - sessionNumbers.get(right.threadId),
    );
  }

  function sortConnectionsByNumber(group) {
    return [...group.items].sort((left, right) => {
      const numbers = connectionNumbers.get(group.threadId)?.byId;
      return (numbers?.get(observedConnectionId(left)) || 0) - (numbers?.get(observedConnectionId(right)) || 0);
    });
  }

  function boundSessionStatus(group) {
    return group.items.some((item) => ["up", "down"].includes(item.activity)) ? "active" : "bound";
  }

  function connectionDensity(count) {
    if (count <= 1) return "full";
    return count === 2 ? "compact" : "state-only";
  }

  function formatConnectionAge(seconds) {
    const value = Math.max(0, Math.floor(Number(seconds) || 0));
    if (value < 60) return `${value} 秒`;
    if (value < 3_600) return `${Math.floor(value / 60)} 分钟`;
    return `${Math.floor(value / 3_600)} 小时`;
  }

  function connectionActivityGlyph(activity) {
    if (activity === "idle") return '<svg class="c-connection-idle" viewBox="0 0 18 14" data-direction="up-right" aria-hidden="true"><path d="M.75 10.5h3l-3 2.5h3" /><path d="M5 5.75h4.25L5 9.25h4.25" /><path d="M10.5.75h6l-6 5h6" /></svg>';
    const direction = activity === "up" ? "up" : "down";
    const path = direction === "up" ? "M6 10V2M3 5l3-3 3 3" : "M6 2v8m3-3-3 3-3-3";
    return `<svg class="c-connection-activity" data-direction="${direction}" viewBox="0 0 12 12" aria-hidden="true"><path d="${path}" /></svg>`;
  }

  function renderHoverDetail(title, details) {
    const rows = details.map(([label, value]) => `<div><dt>${escapeHtml(label)}</dt><dd>${escapeHtml(value)}</dd></div>`).join("");
    return `<span class="c-hover-card" aria-hidden="true"><strong>${escapeHtml(title)}</strong><dl>${rows}</dl></span>`;
  }

  function renderConnectionChip({ status, name, details, glyph = "", connectionId = "", eventId = "", shortName = "" }) {
    const label = `${name}，${details.map(([key, value]) => `${key} ${value}`).join("，")}`;
    const connectionAttribute = connectionId ? ` data-connection-id="${escapeHtml(connectionId)}"` : "";
    const eventAttribute = eventId ? ` data-connection-event-id="${escapeHtml(eventId)}"` : "";
    const key = eventId ? `event:${eventId}` : connectionId ? `connection:${connectionId}` : `prewarm:${name}`;
    const shortNameAttribute = shortName ? ` data-short-name="${escapeHtml(shortName)}"` : "";
    return `<span class="c-connection-chip" tabindex="0" data-connection-key="${escapeHtml(key)}"${connectionAttribute}${eventAttribute} aria-label="${escapeHtml(label)}">${connectionIcon(status)}<strong${shortNameAttribute}>${escapeHtml(name)}</strong>${glyph}${renderHoverDetail(name, details)}</span>`;
  }

  function renderBoundSession(group) {
    const items = sortConnectionsByNumber(group);
    const info = sessionInfos.get(group.threadId);
    const counts = items.reduce((result, item) => {
      const activity = ["up", "down"].includes(item.activity) ? item.activity : "idle";
      result[activity] += 1;
      return result;
    }, { up: 0, down: 0, idle: 0 });
    const name = sessionName(group.threadId);
    const details = items.map((item) => {
      const activity = ["up", "down"].includes(item.activity) ? item.activity : "idle";
      const activityLabel = activity === "up"
        ? "正在发送"
        : activity === "down"
          ? "正在接收"
          : `空闲 ${formatConnectionAge(item.idleSeconds)}`;
      const reclaim = item.reclaimPolicy === "threadEnd" ? "随线程结束回收" : "按连接策略回收";
      const connectionId = observedConnectionId(item);
      return renderConnectionChip({
        status: activity === "idle" ? "bound" : "active",
        name: connectionName(group.threadId, connectionId),
        details: [
          ["状态", activityLabel],
          ["所属会话", name],
          ["连接 ID", connectionId],
          ["回收", reclaim],
        ],
        glyph: connectionActivityGlyph(activity),
        connectionId,
        shortName: connectionShortName(group.threadId, connectionId),
      });
    }).join("");
    const sessionDetails = [
      ...sessionIdentityDetails(group.threadId),
      ["连接", `${items.length} 条`],
      ["传输", `发送 ${counts.up} · 接收 ${counts.down} · 空闲 ${counts.idle}`],
    ];
    const summary = `${name}，${info?.isSubagent ? "子会话，" : ""}${items.length} 条连接，发送 ${counts.up}，接收 ${counts.down}，空闲 ${counts.idle}`;
    return `<div class="c-connection-session c-connection-session--bound" role="group" data-connection-key="bound:${escapeHtml(group.threadId)}" data-density="${connectionDensity(items.length)}" data-thread-id="${escapeHtml(group.threadId)}" aria-label="${escapeHtml(summary)}"><div class="c-connection-session__summary" tabindex="0" aria-label="${escapeHtml(summary)}">${sessionIcon(boundSessionStatus(group), Boolean(info?.isSubagent))}<strong>${name}</strong><span class="c-connection-session__count">×${items.length}</span>${renderHoverDetail(name, sessionDetails)}</div><span class="c-connection-session__separator" aria-hidden="true"></span><div class="c-connection-session__connections">${details}</div></div>`;
  }

  function renderClosedSession(group, status) {
    const name = sessionName(group.threadId);
    const items = sortConnectionsByNumber(group);
    const info = sessionInfos.get(group.threadId);
    const events = items.map((item) => {
      const connectionId = observedConnectionId(item);
      return renderConnectionChip({
        status: item.normal ? "closed" : "error",
        name: connectionName(group.threadId, connectionId),
        details: [
          ["结果", item.normal ? "正常关闭" : "异常关闭"],
          ["原因", item.reason],
          ["关闭于", `${formatConnectionAge(item.agoSeconds)}前`],
          ["所属会话", name],
          ["连接 ID", connectionId],
        ],
        connectionId,
        eventId: item.id,
        shortName: connectionShortName(group.threadId, connectionId),
      });
    }).join("");
    const abnormalCount = items.filter((item) => !item.normal).length;
    const sessionState = status === "closed" ? "已释放" : status === "pending" ? "恢复中" : "仍在绑定";
    const sessionDetails = [
      ...sessionIdentityDetails(group.threadId),
      ["会话状态", sessionState],
      ["关闭记录", `${items.length} 条`],
      ["异常", `${abnormalCount} 条`],
    ];
    const summary = `${name}，${info?.isSubagent ? "子会话，" : ""}${sessionState}，${items.length} 条近期关闭记录，异常 ${abnormalCount}`;
    const density = closedSessionLayouts.get(group.threadId)?.density || "full";
    return `<div class="c-connection-session c-connection-session--closed" role="group" data-connection-key="closed:${escapeHtml(group.threadId)}" data-auto-density data-density="${density}" data-thread-id="${escapeHtml(group.threadId)}" aria-label="${escapeHtml(summary)}"><div class="c-connection-session__summary" tabindex="0" aria-label="${escapeHtml(summary)}">${sessionIcon(status, Boolean(info?.isSubagent))}<strong>${name}</strong><span class="c-connection-session__count">×${items.length}</span>${renderHoverDetail(name, sessionDetails)}</div><span class="c-connection-session__separator" aria-hidden="true"></span><div class="c-connection-session__connections">${events}</div></div>`;
  }

  function closedConnectionsFit(connections) {
    const chips = Array.from(connections.children ?? []);
    const rowGap = Number.parseFloat(getComputedStyle(connections).columnGap) || 0;
    const requiredWidth = chips.reduce((total, chip) => {
      const style = getComputedStyle(chip);
      const parts = Array.from(chip.children ?? []).filter((part) => {
        const partStyle = getComputedStyle(part);
        return partStyle.display !== "none" && partStyle.position !== "absolute";
      });
      const innerGap = (Number.parseFloat(style.columnGap) || 0) * Math.max(0, parts.length - 1);
      const inset = [style.paddingLeft, style.paddingRight, style.borderLeftWidth, style.borderRightWidth]
        .reduce((sum, value) => sum + (Number.parseFloat(value) || 0), 0);
      const contentWidth = parts.reduce((sum, part) => {
        const visibleWidth = part.getBoundingClientRect().width;
        return sum + Math.max(Number(part.scrollWidth) || 0, visibleWidth);
      }, 0);
      return total + contentWidth + innerGap + inset;
    }, rowGap * Math.max(0, chips.length - 1));
    return requiredWidth <= Number(connections.clientWidth) + 0.5;
  }

  function fitClosedSessionDensities(list = $('[data-connection-list="closed"]')) {
    if (typeof getComputedStyle !== "function") return;
    Array.from(list?.querySelectorAll?.("[data-auto-density]") ?? []).forEach((session) => {
      const connections = session.querySelector?.(".c-connection-session__connections");
      if (!connections || !Number(connections.clientWidth)) return;
      const signature = Array.from(connections.children ?? [], (chip) => chip.children?.[1]?.dataset?.shortName || "").join(",");
      const layoutKey = `${connections.clientWidth}:${signature || connections.children?.length || 0}`;
      const cached = closedSessionLayouts.get(session.dataset.threadId);
      if (cached?.key === layoutKey) {
        session.dataset.density = cached.density;
        return;
      }
      const density = CONNECTION_DENSITIES.find((candidate) => {
        session.dataset.density = candidate;
        return closedConnectionsFit(connections);
      }) || "state-only";
      session.dataset.density = density;
      if (session.dataset.threadId) closedSessionLayouts.set(session.dataset.threadId, { key: layoutKey, density });
    });
  }

  function renderTransitionDetails(item, identityDetail) {
    return `<dl><div><dt>操作</dt><dd>${escapeHtml(item.label)}</dd></div><div><dt>身份</dt><dd>${escapeHtml(identityDetail)}</dd></div><div><dt>已用时</dt><dd>${formatConnectionAge(item.elapsedSeconds)}</dd></div><div><dt>详情</dt><dd>${escapeHtml(item.detail)}</dd></div></dl>`;
  }

  function renderTransitionItem(item, threadId) {
    const connectionId = observedConnectionId(item);
    const identity = `${sessionName(threadId)} · ${connectionName(threadId, connectionId)}`;
    const attributes = ` data-thread-id="${escapeHtml(threadId)}" data-connection-id="${escapeHtml(connectionId)}"`;
    const summary = `${identity}，${item.label}，${item.stage}`;
    return `<details class="c-connection-transition" data-connection-key="transition:${escapeHtml(item.id)}" data-transition-id="${escapeHtml(item.id)}"${attributes}><summary aria-label="${escapeHtml(summary)}">${connectionIcon("pending")}<strong>${escapeHtml(identity)}</strong><span>${escapeHtml(item.stage)}</span></summary>${renderTransitionDetails(item, connectionId)}</details>`;
  }

  function renderPoolTransition(item) {
    return `<details class="c-connection-transition" data-connection-key="transition:${escapeHtml(item.id)}" data-transition-id="${escapeHtml(item.id)}"><summary>${connectionIcon("pending")}<strong>${escapeHtml(item.label)}</strong><span>${escapeHtml(item.stage)}</span></summary>${renderTransitionDetails(item, item.id)}</details>`;
  }

  function renderConnectionInspector({ force = false } = {}) {
    const panel = $("[data-connection-panel]");
    if (!panel) return;
    const snapshot = normalizeConnectionSnapshot(connectionSnapshot);
    const recentClosed = snapshot.recentClosed.slice(0, RECENT_CLOSED_LIMIT);
    const closedThreads = new Set(recentClosed.map(connectionThreadId));
    for (const threadId of closedSessionLayouts.keys()) {
      if (!closedThreads.has(threadId)) closedSessionLayouts.delete(threadId);
    }
    const connectionNumbersChanged = reconcileConnectionNumbers(snapshot, recentClosed);
    if (connectionNumbersChanged && state.tab === "live") {
      new Set(displayedRequests.map((request) => String(request?.threadId || request?.thread_id || "").trim()).filter(Boolean))
        .forEach(refreshRequestDetailRows);
    }
    const activityCounts = snapshot.boundThreads.reduce((counts, item) => {
      const activity = ["up", "down"].includes(item.activity) ? item.activity : "idle";
      counts[activity] += 1;
      return counts;
    }, { up: 0, down: 0, idle: 0 });
    Object.entries(activityCounts).forEach(([activity, count]) => {
      const target = $(`[data-connection-summary="${activity}"]`);
      if (target) target.textContent = numberFormatter.format(count);
    });
    const summaryLabel = `发送 ${activityCounts.up}，接收 ${activityCounts.down}，休眠 ${activityCounts.idle}`;
    const summaryTrigger = $("[data-connection-summary-trigger]");
    if (summaryTrigger) {
      const actionLabel = connectionPanelOpen
        ? "点击或上拉收起连接检查器，左右拖动可移动"
        : "左右拖动移动，点击或下拉展开连接检查器";
      summaryTrigger.setAttribute("aria-label", `${summaryLabel}，${actionLabel}`);
      summaryTrigger.dataset.tooltip = "左右拖动移动 · 点击或下拉展开";
      if (connectionPanelOpen) summaryTrigger.setAttribute("title", "左右拖动移动 · 点击或上拉收起");
      else summaryTrigger.removeAttribute?.("title");
    }
    if (!connectionPanelOpen && !force) return;
    const boundGroups = groupConnectionsByThread(snapshot.boundThreads);
    const sessionStatuses = new Map(
      boundGroups.map((group) => [group.threadId, boundSessionStatus(group)]),
    );
    snapshot.transitions.forEach((item) => {
      const threadId = connectionThreadId(item);
      if (threadId && !sessionStatuses.has(threadId)) sessionStatuses.set(threadId, "pending");
    });
    const total = $("[data-connection-total]");
    if (total) total.textContent = numberFormatter.format(snapshot.currentConnections);

    const counts = {
      prewarm: snapshot.prewarm,
      bound: snapshot.boundThreads.length,
      transitions: snapshot.transitions.length,
      closed: recentClosed.length,
    };
    Object.entries(counts).forEach(([group, count]) => {
      const target = $(`[data-connection-count="${group}"]`);
      if (target) target.textContent = numberFormatter.format(count);
    });

    const prewarm = $("[data-connection-list=\"prewarm\"]");
    if (prewarm) {
      connectionDom.reconcileList(prewarm, snapshot.prewarm
        ? Array.from({ length: snapshot.prewarm }, (_, index) => renderConnectionChip({
          status: "warm",
          name: `P${String(index + 1).padStart(2, "0")}`,
          details: [
            ["状态", "空白预热"],
            ["回收", "容量压力时回收"],
          ],
        })).join("")
        : '<span class="c-connection-empty">暂无可用连接</span>');
    }

    const bound = $("[data-connection-list=\"bound\"]");
    if (bound) {
      connectionDom.reconcileList(bound, snapshot.boundThreads.length
        ? boundGroups.map(renderBoundSession).join("")
        : '<span class="c-connection-empty">暂无绑定会话</span>');
    }

    const transitions = $("[data-connection-list=\"transitions\"]");
    if (transitions) {
      const expanded = new Set(Array.from(transitions.querySelectorAll?.("details[open][data-transition-id]") ?? [], (item) => item.dataset.transitionId));
      connectionDom.reconcileList(transitions, snapshot.transitions.length
        ? snapshot.transitions.map((item) => {
          const threadId = connectionThreadId(item);
          return threadId ? renderTransitionItem(item, threadId) : renderPoolTransition(item);
        }).join("")
        : '<span class="c-connection-empty">当前没有连接操作</span>');
      Array.from(transitions.querySelectorAll?.("details[data-transition-id]") ?? []).forEach((item) => {
        item.open = expanded.has(item.dataset.transitionId);
      });
    }

    const closed = $("[data-connection-list=\"closed\"]");
    if (closed) {
      connectionDom.reconcileList(closed, recentClosed.length
        ? groupConnectionsByThread(recentClosed)
          .map((group) => renderClosedSession(group, sessionStatuses.get(group.threadId) || "closed"))
          .join("")
        : '<span class="c-connection-empty">暂无关闭记录</span>');
      fitClosedSessionDensities(closed);
    }

    const message = $("[data-connection-message]");
    if (message) {
      message.hidden = !connectionLoading && !connectionError;
      message.textContent = connectionError
        ? `连接状态读取失败：${connectionError}`
        : connectionLoading
          ? "正在读取当前 WebSocket 连接…"
          : "";
    }
    syncConnectionHoverCard();
  }

  function setConnectionPanelOpen(open, { restoreFocus = true, trigger = null, fromProgress = null } = {}) {
    const summary = $("[data-connection-summary-trigger]");
    const panel = $("[data-connection-panel]");
    const dock = $("[data-connection-dock]");
    const nextOpen = Boolean(open);
    const dragProgress = Number.isFinite(fromProgress) ? Math.max(0, Math.min(1, fromProgress)) : null;
    const panelWasVisible = Boolean(panel && !panel.hidden);
    const previousSummaryTop = summary?.getBoundingClientRect?.().top;
    cancelMotion(summary);
    cancelMotion(panel);
    panel?.classList?.remove?.("is-closing");
    panel?.classList?.remove?.("is-drag-preview");
    if (summary?.style) summary.style.transform = "";
    if (panel?.style) {
      panel.style.clipPath = "";
      panel.style.opacity = "";
      panel.style.filter = "";
    }
    connectionPanelOpen = nextOpen;
    if (!connectionPanelOpen) closeConnectionHoverCard();
    if (connectionPanelOpen && trigger) connectionPanelTrigger = trigger;
    all('[data-action="toggle-connections"]').forEach((control) => {
      control.setAttribute("aria-expanded", String(connectionPanelOpen));
    });
    if (panel && connectionPanelOpen) panel.hidden = false;
    if (panel && !connectionPanelOpen && panelWasVisible) panel.classList?.add?.("is-closing");
    panel?.setAttribute?.("aria-hidden", String(!connectionPanelOpen));
    if (dock) {
      dock.dataset.open = String(connectionPanelOpen);
      dock.dataset.phase = connectionPanelOpen ? "opening" : panelWasVisible ? "closing" : "closed";
    }
    renderConnectionInspector();
    const nextSummaryTop = summary?.getBoundingClientRect?.().top;
    if (Number.isFinite(previousSummaryTop) && Number.isFinite(nextSummaryTop)) {
      const shift = previousSummaryTop - nextSummaryTop;
      if (Math.abs(shift) > 0.5) {
        playMotion(summary, [
          { transform: `translate3d(0, ${shift}px, 0)` },
          { transform: `translate3d(0, ${shift * 0.18}px, 0)`, offset: 0.78 },
          { transform: "translate3d(0, 0, 0)" },
        ], motion.pageMs);
      }
    }
    if (panel) {
      if (connectionPanelOpen) {
        const keyframes = dragProgress === null ? [
          { opacity: 0.56, clipPath: "inset(0 0 100% 0 round 14px)", filter: "blur(2px)" },
          { opacity: 0.96, clipPath: "inset(0 0 18% 0 round 14px)", filter: "blur(0.5px)", offset: 0.78 },
          { opacity: 1, clipPath: "inset(0 0 0 0 round 14px)", filter: "blur(0)" },
        ] : [
          { opacity: 0.45 + 0.55 * dragProgress, clipPath: `inset(0 0 ${(1 - dragProgress) * 100}% 0 round 14px)`, filter: `blur(${(1 - dragProgress) * 2}px)` },
          { opacity: 1, clipPath: "inset(0 0 0 0 round 14px)", filter: "blur(0)" },
        ];
        const animation = playMotion(panel, keyframes, motion.pageMs);
        const finishOpening = () => {
          if (connectionPanelOpen && dock) dock.dataset.phase = "open";
        };
        if (animation) animation.onfinish = finishOpening;
        else finishOpening();
        summary?.focus?.();
      } else if (panelWasVisible) {
        const keyframes = dragProgress === null ? [
          { opacity: 1, clipPath: "inset(0 0 0 0 round 14px)", filter: "blur(0)" },
          { opacity: 0.7, clipPath: "inset(0 0 82% 0 round 14px)", filter: "blur(1px)", offset: 0.78 },
          { opacity: 0.45, clipPath: "inset(0 0 100% 0 round 14px)", filter: "blur(2px)" },
        ] : [
          { opacity: 0.45 + 0.55 * dragProgress, clipPath: `inset(0 0 ${(1 - dragProgress) * 100}% 0 round 14px)`, filter: `blur(${(1 - dragProgress) * 2}px)` },
          { opacity: 0.45, clipPath: "inset(0 0 100% 0 round 14px)", filter: "blur(2px)" },
        ];
        const animation = playMotion(panel, keyframes, motion.pageMs);
        const finishClosing = () => {
          if (connectionPanelOpen) return;
          panel.hidden = true;
          panel.classList?.remove?.("is-closing");
          if (dock) dock.dataset.phase = "closed";
        };
        if (animation) animation.onfinish = finishClosing;
        else finishClosing();
      } else {
        panel.hidden = true;
        if (dock) dock.dataset.phase = "closed";
      }
    }
    if (!connectionPanelOpen && restoreFocus) connectionPanelTrigger?.focus?.();
  }

  function setConnectionDockOffset(value) {
    const dock = $("[data-connection-dock]");
    if (!dock) return;
    const viewportWidth = Number(window.innerWidth) || document.documentElement?.clientWidth || 0;
    const dockWidth = Number(dock.offsetWidth) || dock.getBoundingClientRect?.().width || 0;
    const limit = Math.max(0, (viewportWidth - dockWidth) / 2 - 12);
    connectionDockOffset = Math.max(-limit, Math.min(limit, Number(value) || 0));
    dock.style.setProperty("--connection-dock-offset", `${Math.round(connectionDockOffset)}px`);
  }

  function bindConnectionDock() {
    const dock = $("[data-connection-dock]");
    const grip = $("[data-connection-grip]");
    if (!dock || !grip) return;
    let drag = null;
    let suppressClick = false;

    const applyVerticalProgress = (progress) => {
      const value = Math.max(0, Math.min(1, progress));
      const hiddenPercent = Math.round((1 - value) * 1_000) / 10;
      drag.progress = value;
      grip.style.transform = `translate3d(0, ${Math.round(drag.panelHeight * value)}px, 0)`;
      drag.panel.style.clipPath = `inset(0 0 ${hiddenPercent}% 0 round 14px)`;
      drag.panel.style.opacity = String(0.45 + 0.55 * value);
      drag.panel.style.filter = `blur(${(1 - value) * 2}px)`;
    };

    const startVerticalDrag = () => {
      const panel = $("[data-connection-panel]");
      if (!panel) return false;
      cancelMotion(grip);
      cancelMotion(panel);
      panel.classList?.remove?.("is-closing");
      panel.hidden = false;
      renderConnectionInspector({ force: true });
      drag.panel = panel;
      drag.panelHeight = Math.max(1, Number(panel.getBoundingClientRect?.().height) || Number(panel.scrollHeight) || 1);
      panel.classList?.add?.("is-drag-preview");
      panel.setAttribute?.("aria-hidden", String(!drag.startedOpen));
      dock.dataset.phase = drag.startedOpen ? "dragging-close" : "dragging-open";
      applyVerticalProgress(drag.startedOpen ? 1 : 0);
      return true;
    };

    grip.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      drag = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        lastY: event.clientY,
        startOffset: connectionDockOffset,
        startedOpen: connectionPanelOpen,
        axis: null,
        progress: connectionPanelOpen ? 1 : 0,
        moved: false,
      };
      dock.classList.add("is-dragging");
      grip.setPointerCapture?.(event.pointerId);
    });
    grip.addEventListener("pointermove", (event) => {
      if (!drag || event.pointerId !== drag.pointerId) return;
      const deltaX = event.clientX - drag.startX;
      const deltaY = event.clientY - drag.startY;
      drag.lastY = event.clientY;
      if (!drag.axis && Math.hypot(deltaX, deltaY) > 3) {
        drag.axis = Math.abs(deltaX) > Math.abs(deltaY) ? "x" : "y";
        if (drag.axis === "y" && !startVerticalDrag()) drag.axis = "x";
      }
      if (!drag.axis) return;
      drag.moved = true;
      if (drag.axis === "x") setConnectionDockOffset(drag.startOffset + deltaX);
      else applyVerticalProgress((drag.startedOpen ? 1 : 0) + deltaY / drag.panelHeight);
      event.preventDefault();
    });
    const finishDrag = (event) => {
      if (!drag || event.pointerId !== drag.pointerId) return;
      const completed = drag;
      const endY = Number.isFinite(event.clientY) ? event.clientY : completed.lastY;
      suppressClick = completed.moved;
      if (suppressClick) window.setTimeout?.(() => { suppressClick = false; }, 0);
      dock.classList.remove("is-dragging");
      grip.releasePointerCapture?.(event.pointerId);
      drag = null;
      if (completed.axis === "y") {
        const distance = endY - completed.startY;
        const targetOpen = event.type === "pointercancel"
          ? completed.startedOpen
          : completed.startedOpen
            ? distance > -CONNECTION_DRAG_THRESHOLD_PX
            : distance >= CONNECTION_DRAG_THRESHOLD_PX;
        setConnectionPanelOpen(targetOpen, {
          trigger: targetOpen && !completed.startedOpen ? grip : null,
          fromProgress: completed.progress,
        });
      }
    };
    grip.addEventListener("pointerup", finishDrag);
    grip.addEventListener("pointercancel", finishDrag);
    grip.addEventListener("click", (event) => {
      if (!suppressClick) return;
      suppressClick = false;
      event.preventDefault();
      event.stopPropagation?.();
    });
    grip.addEventListener("keydown", (event) => {
      if (event.key === "ArrowUp" && connectionPanelOpen) setConnectionPanelOpen(false);
      else if (event.key === "ArrowLeft") setConnectionDockOffset(connectionDockOffset - 24);
      else if (event.key === "ArrowRight") setConnectionDockOffset(connectionDockOffset + 24);
      else if (event.key === "Home") setConnectionDockOffset(0);
      else return;
      event.preventDefault();
    });
    window.addEventListener("resize", () => {
      setConnectionDockOffset(connectionDockOffset);
      fitClosedSessionDensities();
    }, { passive: true });
    setConnectionDockOffset(0);
  }

  function syncLiveRequests() {
    if (streamPaused) return;
    const nextRequests = (Array.isArray(state.recentRequests) ? state.recentRequests : [])
      .filter((request) => Number(request.id) > clearedThroughId)
      .slice(-100);
    const currentIds = new Set(displayedRequests.map((request) => String(request.id)));
    const nextIds = nextRequests.map((request) => String(request.id));
    liveStreamChanged ||= nextIds.length !== displayedRequests.length || nextIds.some((id, index) => id !== String(displayedRequests[index]?.id));
    if (!liveTailFollowing) unseenLiveRequests += nextIds.filter((id) => !currentIds.has(id)).length;
    displayedRequests = nextRequests;
  }

  function renderRequestRow(request, isNew = false) {
    const status = Number(request.status) || 0;
    const fallback = request.result === "fallback";
    const recovering = request.failurePhase === "hybridIdle";
    const releaseRebuild = recovering && status === 1012 && request.failureReason === "service restarting";
    const failed = request.result === "error" && !recovering;
    const route = REQUEST_ROUTE_LABELS[request.route];
    const protocol = route ?? request.transport;
    const networkIssue = isNetworkIssue(request);
    const detail = requestFailureDetail(request, { releaseRebuild, recovering });
    const tooltipId = requestDetailTooltipId(request.id);
    const transportLabel = networkIssue
      ? `${protocol} · 网络异常`
      : releaseRebuild
        ? "Hybrid WS · 发布重建"
        : recovering
          ? `${protocol} · 连接恢复`
          : failed
            ? `${protocol} · ${requestFailureLabel(request)}`
            : route ?? (fallback ? `${request.transport} · 回退` : request.transport);
    const networkMarkup = requestDetailMarkup(request, detail, tooltipId, transportLabel);
    return `<tr class="c-request-row${isNew ? " is-new" : ""}" data-request-id="${escapeHtml(request.id)}"><td>${telemetry.formatClock(request.timestampMs)}</td><td><span class="c-request-status c-request-status--${status < 400 && !failed ? "success" : "error"}">${numberFormatter.format(status)}</span></td><td><code>${escapeHtml(request.path)}</code></td><td><strong>${telemetry.formatBytes(request.rawBytes)}</strong><span aria-hidden="true">→</span><strong>${telemetry.formatBytes(request.sentBytes)}</strong></td><td><div class="c-transport${fallback || recovering ? " c-transport--fallback" : failed ? " c-transport--error" : ""}">${networkMarkup}</div></td><td>${telemetry.formatRate(request.rawBytes, request.sentBytes)}</td></tr>`;
  }

  function renderLiveFollow() {
    const control = $("[data-live-follow]");
    if (control) control.hidden = liveTailFollowing;
    const label = $("[data-live-follow-label]");
    if (label) label.textContent = unseenLiveRequests ? `${numberFormatter.format(unseenLiveRequests)} 条新请求` : "回到最新";
  }

  function followLiveTail() {
    liveTailFollowing = true;
    unseenLiveRequests = 0;
    const terminal = $(".c-terminal__window");
    if (terminal) terminal.scrollTop = terminal.scrollHeight;
    renderLiveFollow();
  }

  function renderLiveStream({ animateNew = true } = {}) {
    const body = $("[data-request-stream]");
    if (body) {
      const nextIds = displayedRequests.map((request) => String(request.id));
      const terminal = $(".c-terminal__window");
      if (!liveStreamHydrated) {
        restoreNetworkTooltip();
        body.innerHTML = displayedRequests.map((request) => renderRequestRow(request)).join("");
        liveStreamHydrated = true;
        renderedRequestIds = nextIds;
      } else if (nextIds.length !== renderedRequestIds.length || nextIds.some((id, index) => id !== renderedRequestIds[index])) {
        restoreNetworkTooltip();
        let overlap = Math.min(renderedRequestIds.length, nextIds.length);
        while (overlap && renderedRequestIds.slice(-overlap).some((id, index) => id !== nextIds[index])) overlap -= 1;
        const newRequests = displayedRequests.slice(overlap);
        if (!overlap && renderedRequestIds.length) {
          body.innerHTML = displayedRequests.map((request) => renderRequestRow(request)).join("");
        } else {
          const removed = renderedRequestIds.length - overlap;
          for (let index = 0; index < removed; index += 1) body.firstElementChild?.remove();
          if (newRequests.length) body.insertAdjacentHTML("beforeend", newRequests.map((request) => renderRequestRow(request, animateNew)).join(""));
          if (animateNew && newRequests.length) {
            const latest = newRequests.at(-1);
            const rawBytes = Math.max(0, Number(latest.rawBytes) || 0);
            const savedBytes = Math.max(0, rawBytes - (Number(latest.sentBytes) || 0));
            window.TurboStrands?.pulse(rawBytes ? savedBytes / rawBytes : 0);
          }
        }
        renderedRequestIds = nextIds;
      }
    }
    const empty = $("[data-stream-empty]");
    if (empty) {
      empty.hidden = displayedRequests.length > 0;
      empty.textContent = streamPaused ? "请求流已暂停。" : clearedThroughId > 0 ? "请求流已清空，不影响聚合统计；下一条请求到达时会继续显示。" : "等待第一条真实请求。";
    }
    all("[data-live-count]").forEach((target) => {
      target.textContent = numberFormatter.format(displayedRequests.length);
    });
    const streamState = $("[data-live-stream-state]");
    if (streamState) streamState.classList?.toggle("is-paused", streamPaused);
    const streamLabel = $("[data-live-stream-label]");
    if (streamLabel) streamLabel.textContent = streamPaused ? "已暂停" : "实时更新";
    const toggle = $('[data-action="toggle-stream"]');
    if (toggle) toggle.setAttribute("aria-pressed", String(streamPaused));
    const actionLabel = $("[data-live-action-label]");
    if (actionLabel) actionLabel.textContent = streamPaused ? "继续" : "暂停";
    const terminal = $(".c-terminal__window");
    if (terminal && !streamPaused && liveTailFollowing && liveStreamChanged) terminal.scrollTop = terminal.scrollHeight;
    liveStreamChanged = false;
    renderLiveFollow();
  }

  function syncChartTabStops() {
    const slots = Array.from(all("[data-stat-bars] .c-bar-slot"));
    if (!slots.length) return;
    activeChartIndex = Math.max(0, Math.min(activeChartIndex, slots.length - 1));
    slots.forEach((slot, index) => { slot.tabIndex = index === activeChartIndex ? 0 : -1; });
  }

  function handleChartKeydown(event, currentSlot) {
    const slots = Array.from(all("[data-stat-bars] .c-bar-slot"));
    const currentIndex = slots.indexOf(currentSlot);
    if (currentIndex < 0) return false;
    const keys = { ArrowRight: 1, ArrowLeft: -1, Home: -currentIndex, End: slots.length - 1 - currentIndex };
    if (!Object.hasOwn(keys, event.key)) return false;
    event.preventDefault();
    activeChartIndex = (currentIndex + keys[event.key] + slots.length) % slots.length;
    syncChartTabStops();
    slots[activeChartIndex].focus();
    return true;
  }

  function renderStatistics() {
    const range = Number($('[data-filter="range"]')?.value ?? 1_440);
    const transport = $('[data-filter="transport"]')?.value ?? "all";
    const result = $('[data-filter="result"]')?.value ?? "all";
    const chart = telemetry.selectWindow(state.trafficWindows, range);
    const buckets = chart?.buckets ?? [];
    const totals = telemetry.summarizeBuckets(buckets, transport, result);
    const speed = telemetry.estimateSpeed(buckets, transport, result);
    const values = {
      requests: numberFormatter.format(totals.requests),
      "raw-bytes": telemetry.formatBytes(totals.rawBytes),
      "sent-bytes": telemetry.formatBytes(totals.sentBytes),
      "saved-bytes": telemetry.formatBytes(Math.max(0, totals.rawBytes - totals.sentBytes)),
      "savings-rate": telemetry.formatRate(totals.rawBytes, totals.sentBytes),
      "speed-gain": telemetry.formatSpeedGain(speed),
    };
    all("[data-stat]").forEach((target) => {
      target.textContent = values[target.dataset.stat] ?? "";
    });

    const transportLabel = transport === "all" ? "全部方式" : transport === "WS" ? "WebSocket" : "HTTP";
    const resultLabel = result === "all" ? "全部结果" : result === "success" ? "成功" : result === "fallback" ? "回退" : "失败";
    const summary = $("[data-stats-summary]");
    if (summary) summary.textContent = `${RANGE_LABELS[range] ?? RANGE_LABELS[1440]} / ${transportLabel} / ${resultLabel}`;
    const granularity = $("[data-stat-granularity]");
    if (granularity) granularity.textContent = telemetry.granularityLabel(chart?.bucketSeconds ?? 3_600);

    const bars = $("[data-stat-bars]");
    if (bars) {
      bars.style.setProperty("--chart-bucket-count", String(buckets.length || 1));
      const bucketValues = buckets.map((bucket) => telemetry.bucketTotals(bucket, transport, result));
      const maxRequests = Math.max(...bucketValues.map((bucket) => bucket.requests), 1);
      const markup = buckets.map((bucket, index) => {
        const value = bucketValues[index];
        const saved = Math.max(0, value.rawBytes - value.sentBytes);
        const time = `${telemetry.formatChartTime(bucket.startMs, range)}–${telemetry.formatChartTime(bucket.endMs, range)}`;
        const height = value.requests ? Math.round(12 + value.requests / maxRequests * 88) : 2;
        const sentShare = value.rawBytes ? Math.round(value.sentBytes / value.rawBytes * 100) : 100;
        const tooltipId = `chart-tooltip-${index}`;
        return `<span class="c-bar-slot${value.requests ? "" : " is-empty"}" style="--bar: ${height}%; --sent-share: ${sentShare}%" tabindex="${index === 0 ? 0 : -1}" role="img" aria-describedby="${tooltipId}" aria-label="${time}，${numberFormatter.format(value.requests)} 个请求，发送 ${telemetry.formatBytes(value.sentBytes)}，节省 ${telemetry.formatBytes(saved)}"><i class="c-bar"></i><span id="${tooltipId}" class="c-bar-tooltip" role="tooltip"><strong>时间</strong><span>${time}</span><strong>请求数</strong><span>${numberFormatter.format(value.requests)}</span><strong>发送</strong><span>${telemetry.formatBytes(value.sentBytes)}</span><strong>节省</strong><span>${telemetry.formatBytes(saved)}</span></span></span>`;
      }).join("");
      if (renderedBarMarkup !== markup) {
        bars.innerHTML = markup;
        renderedBarMarkup = markup;
        activeChartIndex = Math.min(activeChartIndex, Math.max(0, buckets.length - 1));
        syncChartTabStops();
      }
    }
    const axis = $("[data-stat-axis]");
    if (axis) {
      if (buckets.length) {
        const middle = buckets[Math.floor(buckets.length / 2)].startMs;
        axis.innerHTML = [buckets[0].startMs, middle, chart.currentPeriodStartMs]
          .map((timestamp) => `<span>${telemetry.formatChartTime(timestamp, range)}</span>`)
          .join("");
      } else axis.innerHTML = "";
    }
    const windows = $("[data-stat-windows]");
    if (windows) {
      windows.innerHTML = ROLLING_WINDOWS.map((minutes) => {
        const window = telemetry.selectWindow(state.trafficWindows, minutes);
        const windowTotals = telemetry.summarizeBuckets(window?.buckets ?? [], transport, result);
        return `<article class="c-window-card"><header><span>${RANGE_LABELS[minutes]}</span><strong>${numberFormatter.format(windowTotals.requests)} 个请求</strong></header><div><p><span>请求数</span><strong>${numberFormatter.format(windowTotals.requests)}</strong></p><p><span>原始 → 发送</span><strong>${telemetry.formatBytes(windowTotals.rawBytes)} → ${telemetry.formatBytes(windowTotals.sentBytes)}</strong></p><p><span>节省率</span><strong>${telemetry.formatRate(windowTotals.rawBytes, windowTotals.sentBytes)}</strong></p></div></article>`;
      }).join("");
    }
    const empty = $("[data-stat-empty]");
    if (empty) empty.hidden = totals.requests > 0;
  }

  function applyStatus(status, options = {}) {
    if (status && typeof status === "object") {
      const previousModels = JSON.stringify(state.catalog?.models || []);
      const previousPolicy = policySignature(state.modelPolicy);
      const preserveCatalogDraft = modelSettingsDirty() || editorDraftDirty();
      const nextCapabilities = status.transportCapabilities && typeof status.transportCapabilities === "object"
        ? { ...status.transportCapabilities }
        : state.transportCapabilities;
      state = {
        ...state,
        ...status,
        // ...(options.fastVersion != null && options.fastVersion !== fastModelUpdateVersion ? { fastModels: state.fastModels } : {}),
        ...(nextCapabilities ? { transportCapabilities: nextCapabilities } : {}),
        technicalDetail: "",
      };
      if (status.catalog && JSON.stringify(status.catalog.models || []) !== previousModels && !preserveCatalogDraft) catalogDraft = null;
      if (status.modelPolicy && policySignature(status.modelPolicy) !== previousPolicy && !preserveCatalogDraft) modelPolicyDraft = null;
      applySessionNames(state.sessionNames);
      if (["available", "downloaded"].includes(String(state.updateState).toLowerCase()) && updatePreference.dismissedDay !== updateDayKey()) {
        updateBubbleOpen = true;
      }
    }
    syncLiveRequests();
    renderState(options);
    if (!refreshing && state.tab === "live" && connectionPanelOpen) renderConnectionInspector();
  }

  function applyPreviewAction(command, args) {
    state.technicalDetail = "";
    if (command === "set_compression") {
      state.compressionEnabled = args.enabled;
      state.compressionVerified = false;
    }
    if (command === "set_websocket") {
      state.websocketEnabled = args.enabled;
      state.websocketVerified = false;
      state.websocketZstdVerified = false;
      state.websocketState = args.enabled ? "waiting" : "disabled";
      state.codexState = "restart_required";
      state.restartRequired = true;
    }
    if (command === "set_autostart") state.autostartEnabled = args.enabled;
    if (command === "set_dock_visible") state.dockVisible = args.visible;
    if (command === "restart_codex") {
      state.desktopRestarted = true;
      state.codexState = "waiting_request";
      state.restartRequired = false;
    }
    if (command === "retry_takeover") state.configState = "managed";
    if (command === "set_ai_cove_upstream") {
      state.aiCoveUpstream = true;
      state.aiCoveUpstreamFixAvailable = false;
      state.upstream = "https://api.ai-cove.com/v1";
      state.configState = "managed";
      state.serviceHealthy = true;
    }
    if (command === "set_upstream_override") {
      state.upstream = args.upstream;
      state.aiCoveUpstream = isAiCoveUpstream(args.upstream);
      state.configState = "managed";
      state.serviceHealthy = true;
      state.configMessage = "Preview：强制上游已生效，等待新的请求验证";
    }
    if (command === "confirm_non_ai_cove") state.nonAiCoveConfirmed = true;
    if (command === "reset_route_metrics") {
      state.hybridWs = 0;
      state.hybridColdStartHttp = 0;
      state.hybridRecoveryHttp = 0;
      state.hybridPolicyHttp = 0;
      state.hybridCapabilityHttp = 0;
      state.directHttp = 0;
      state.configMessage = "Preview：路径统计已重置";
    }
    if (command === "check_for_updates") {
      state.updateState = "available";
      state.updateMessage = "Preview：发现可安装的新版本";
    }
    if (command === "install_update") {
      state.updateState = "ready";
      state.updateMessage = "Preview：更新安装流程已完成";
      state.updateProgress = 100;
    }
    state.configMessage = `Preview：${state.configMessage.replace(/^Preview：/, "")}`;
    renderState();
  }

  async function handleAction(action, control) {
    if (action === "ignore-update-bubble") {
      writeUpdatePreference({ ...updatePreference, dismissedDay: updateDayKey() });
      setUpdateBubbleOpen(false);
      $(`[data-ai-cove-trigger]`)?.focus?.();
      return;
    }
    if (action === "install-update-bubble") {
      if (pendingAction) return;
      setUpdateBubbleOpen(false);
      selectTab("config", { focus: true });
      const installControl = $("[data-action='install-update']");
      await handleAction("install-update", installControl);
      return;
    }
    if (action === "toggle-ai-cove-bubble") {
      setAiCoveBubbleOpen(!aiCoveBubbleOpen);
      return;
    }
    if (action === "open-ai-cove") {
      setAiCoveBubbleOpen(false);
      try {
        if (invoke) await invoke("open_ai_cove");
        else window.open?.(AI_COVE_URL, "_blank", "noopener,noreferrer");
      } catch (error) {
        state.configMessage = "无法打开 AI Cove，请在浏览器访问 ai-cove.com。";
        state.technicalDetail = error instanceof Error ? error.message : String(error);
        renderState();
      }
      return;
    }
    if (action === "toggle-connections") {
      if (connectionPanelOpen) {
        setConnectionPanelOpen(false);
      } else {
        setConnectionPanelOpen(true, { trigger: control });
        if (!connectionHydrated) await refreshStatus();
      }
      return;
    }
    if (action === "open-config") {
      selectConfigView("settings");
      selectTab("config", { focus: true });
      return;
    }
    if (action === "follow-live") {
      followLiveTail();
      return;
    }
    if (action === "toggle-stream") {
      streamPaused = !streamPaused;
      if (!streamPaused) syncLiveRequests();
      renderLiveStream({ animateNew: false });
      renderConnectionInspector();
      return;
    }
    if (action === "reset-route-metrics") {
      if (pendingAction) return;
      setRouteResetOpen(!routeResetOpen, { trigger: control });
      return;
    }
    if (action === "cancel-route-reset") {
      setRouteResetOpen(false, { restoreFocus: true });
      return;
    }
    if (action === "confirm-route-reset") {
      if (pendingAction) return;
      setRouteResetOpen(false, { restoreFocus: true });
    }
    if (action === "clear-stream") {
      clearedThroughId = Math.max(clearedThroughId, ...(state.recentRequests ?? []).map((request) => Number(request.id) || 0));
      displayedRequests = [];
      liveTailFollowing = true;
      unseenLiveRequests = 0;
      liveStreamChanged = true;
      renderLiveStream();
      renderConnectionInspector();
      return;
    }
    if (action === "delete-model") {
      if (pendingAction) return;
      const slug = control?.closest?.("[data-model-slug]")?.dataset.modelSlug;
      if (!slug) return;
      if (modelDeleteProtected(control)) return;
      setModelDeleteOpen(slug, control);
      return;
    }
    if (action === "cancel-model-delete") {
      closeModelDeletePopover({ restoreFocus: true });
      return;
    }
    if (action === "confirm-model-delete") {
      if (pendingAction || !pendingDeleteSlug) return;
      const slug = pendingDeleteSlug;
      closeModelDeletePopover();
      await deleteModelEntry(slug);
      return;
    }
    if (action === "create-model") {
      openModelEditor(null, "create");
      return;
    }
    if (action === "repair-model-catalog") {
      if (!invoke || pendingAction || !state.catalog?.problem?.canRepair) return;
      const hadFocus = document.activeElement === control;
      const previousModels = state.catalog.models;
      pendingAction = action;
      catalogMutationVersion += 1;
      catalogRepairError = "";
      renderState();
      try {
        state.catalog = await invoke("repair_model_catalog");
        if (catalogDraft) {
          const unsavedModels = catalogDraft.filter(({ slug }) => !previousModels.some((model) => model.slug === slug)
            && !state.catalog.models.some((model) => model.slug === slug));
          const restoredDraft = mergeSavedModelIntoListDraft(state.catalog.models, catalogDraft, previousModels);
          catalogDraft = restoredDraft ? restoredDraft.concat(unsavedModels) : null;
        }
        modelCatalogActionMessage = "模型目录已修复。";
      } catch (error) {
        catalogRepairError = error instanceof Error ? error.message : String(error);
        const detail = $("[data-model-catalog-error]");
        if (detail) detail.open = true;
      } finally {
        pendingAction = "";
        catalogMutationVersion += 1;
        renderState();
        if (hadFocus && (document.activeElement === control || document.activeElement === document.body)) {
          const next = state.catalog?.problem ? control
            : state.catalog?.restartRequired ? $("[data-model-catalog-restart] button")
            : $("[data-action='discover-models']");
          next?.focus?.();
        }
      }
      return;
    }
    if (action === "discover-models") {
      if (pendingAction) return;
      pendingAction = action;
      discoveryQuery = "";
      const filterInput = $("[data-model-discovery-filter]");
      if (filterInput) filterInput.value = "";
      modelCatalogActionMessage = "正在从上游读取模型…";
      renderState();
      try {
        const result = invoke
          ? await invoke("discover_model_catalog")
          : { models: (state.catalog?.models || []).map(cloneModel), scope: "current_key", sourceVersion: "preview" };
        modelCatalogActionMessage = "";
        discoveredModels = result.models || [];
        renderDiscoveredModels();
        openModelDialog($("[data-model-discovery]"));
      } catch (error) {
        const detail = error instanceof Error ? error.message : String(error);
        modelCatalogActionMessage = "模型发现未完成：" + detail;
        state.configMessage = "模型发现未完成，请检查当前 Provider 和 API Key。";
        state.technicalDetail = detail;
      } finally {
        pendingAction = "";
        renderState();
      }
      return;
    }
    if (action === "import-all-models") {
      void importDiscoveredModels();
      return;
    }
    if (action === "undo-model-settings") {
      catalogDraft = null;
      modelPolicyDraft = null;
      renderedModelCatalogMarkup = "";
      renderState();
      return;
    }
    if (action === "save-model-settings") {
      if (pendingAction) return;
      pendingAction = action;
      renderControls();
      try {
        const saveCatalog = catalogListDirty();
        const savePolicy = policyDraftDirty();
        const unsavedModel = catalogModels().find((model) => !state.catalog?.models?.some((current) => current.slug === model.slug));
        if (saveCatalog && unsavedModel && !modelIsComplete(unsavedModel)) {
          throw new Error("请先编辑 " + (unsavedModel.displayName || unsavedModel.slug) + "，补充上下文和思考能力");
        }
        if (saveCatalog) {
          const updates = catalogModels().map((model, priority) => ({ slug: model.slug, visibility: model.visibility, priority: priority + 1 }));
          state.catalog = invoke
            ? await invoke("update_model_catalog", { updates, expectedRevision: state.catalog.revision })
            : { ...state.catalog, models: updates.map((update) => ({ ...catalogModels().find((model) => model.slug === update.slug), ...update })), restartRequired: true, loaded: false, requestVerified: false, state: "owned" };
        }
        if (savePolicy) {
          const update = { defaultTransport: state.modelPolicy?.defaultTransport || "auto", models: { ...policyModels() } };
          state.modelPolicy = invoke ? await invoke("update_model_policy", { update }) : update;
        }
        if ((saveCatalog || savePolicy) && !state.technicalDetail) {
          catalogDraft = null;
          modelPolicyDraft = null;
        }
      } catch (error) {
        state.catalog = { ...state.catalog, state: "error" };
        state.technicalDetail = error instanceof Error ? error.message : String(error);
      } finally {
        pendingAction = "";
        renderState();
      }
      return;
    }
    const commandAction = action === "confirm-route-reset" ? "reset-route-metrics" : action;
    const [command, buildArgs] = actions[commandAction] ?? [];
    if (!command || pendingAction) return;
    const args = buildArgs?.();
    pendingAction = commandAction;
    if (command === "install_update") renderState();
    else renderControls();
    try {
      if (invoke) {
        if (command === "check_for_updates") markUpdateCheckedToday();
        const status = await (args ? invoke(command, args) : invoke(command));
      if (command === "confirm_non_ai_cove") state.nonAiCoveConfirmed = true;
        applyStatus(status);
      } else applyPreviewAction(command, args);
    } catch (error) {
      if (command === "restart_codex" && invoke) {
        try {
          applyStatus(await invoke("get_app_status"));
        } catch {
          state.configMessage = "Codex 重启未完成，请重试。";
        }
      } else if (command === "install_update") {
        state.updateState = "error";
        state.updateMessage = "更新未完成，请重试。";
        state.updateProgress = 0;
      } else if (command === "retry_takeover") {
        state.configMessage = error instanceof Error ? error.message : String(error);
      } else {
        state.configMessage = "操作未完成，请按提示重试。";
      }
      state.technicalDetail = error instanceof Error ? error.message : String(error);
    } finally {
      pendingAction = "";
      renderState();
    }
  }

  function canRefreshStatus() {
    return !pendingAction || pendingAction === "install-update";
  }

  async function refreshStatus() {
    if (!invoke || !canRefreshStatus() || refreshing || document.hidden || capabilityListenerClosed) return;
    capabilityRefreshPending = false;
    refreshing = true;
    const includeConnections = state.tab === "live";
    if (includeConnections && connectionPanelOpen && !connectionHydrated) {
      connectionLoading = true;
      connectionError = "";
      renderConnectionInspector();
    }
    // const fastVersion = fastModelUpdateVersion;
    const mutationVersion = catalogMutationVersion;
    try {
      const { connectionSnapshot: connections, ...status } = await invoke("get_app_status", { includeConnections });
      if (canRefreshStatus() && mutationVersion === catalogMutationVersion) {
        if (connections) {
          connectionSnapshot = connections;
          connectionHydrated = true;
          connectionError = "";
        }
        const animateNew = statusHydrated;
        statusHydrated = true;
        applyStatus(status, { animateNew /*, fastVersion */ });
      }
    } catch (error) {
      statusHydrated = true;
      state.serviceHealthy = false;
      state.configMessage = "无法读取 Turbo 状态，请确认应用仍在运行后重试。";
      state.technicalDetail = error instanceof Error ? error.message : String(error);
      if (includeConnections) connectionError = state.technicalDetail;
      renderState();
    } finally {
      refreshing = false;
      connectionLoading = false;
      if (includeConnections && state.tab === "live") renderConnectionInspector();
      if (capabilityRefreshPending) void refreshStatus();
    }
  }

  function handleTabKeydown(event, currentTab) {
    const currentIndex = TABS.indexOf(currentTab.dataset.tab);
    const keys = { ArrowRight: 1, ArrowLeft: -1, Home: -currentIndex, End: TABS.length - 1 - currentIndex };
    if (!Object.hasOwn(keys, event.key)) return;
    event.preventDefault();
    selectTab(TABS[(currentIndex + keys[event.key] + TABS.length) % TABS.length], { focus: true });
  }

  function handleConfigViewKeydown(event, currentTab) {
    const views = CONFIG_VIEWS;
    const currentIndex = views.indexOf(currentTab.dataset.configView);
    const keys = { ArrowRight: 1, ArrowLeft: -1, Home: -currentIndex, End: views.length - 1 - currentIndex };
    if (!Object.hasOwn(keys, event.key)) return;
    event.preventDefault();
    selectConfigView(views[(currentIndex + keys[event.key] + views.length) % views.length], { focus: true });
  }

  function bindDotField() {
    const surface = $(".turbo-panels");
    const canvas = surface?.querySelector("[data-dot-field]");
    const context = canvas?.getContext("2d");
    if (!surface || !canvas || !context) return;
    const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
    const finePointer = window.matchMedia("(pointer: fine)");
    const dots = [];
    const pointer = { x: 0, y: 0, lastX: 0, lastY: 0, lastTime: 0, engagement: 0, inside: false };
    let width = 0;
    let height = 0;
    let frame = 0;

    function draw() {
      context.clearRect(0, 0, width, height);
      const color = context.createLinearGradient(0, 0, width, height);
      color.addColorStop(0, "rgba(112, 216, 238, 0.26)");
      color.addColorStop(0.52, "rgba(114, 217, 155, 0.44)");
      color.addColorStop(1, "rgba(112, 216, 238, 0.18)");
      context.fillStyle = color;
      dots.forEach((dot) => {
        context.beginPath();
        context.arc(dot.x + dot.dx, dot.y + dot.dy, 1.2, 0, Math.PI * 2);
        context.fill();
      });
    }

    function resize() {
      const bounds = surface.getBoundingClientRect();
      if (!bounds.width || !bounds.height) return;
      width = bounds.width;
      height = bounds.height;
      const dpr = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
      canvas.style.width = `${width}px`;
      canvas.style.height = `${height}px`;
      context.setTransform(dpr, 0, 0, dpr, 0, 0);
      dots.length = 0;
      for (let y = 9; y < height; y += 18) {
        for (let x = 9; x < width; x += 18) dots.push({ x, y, dx: 0, dy: 0 });
      }
      draw();
      canvas.dataset.dotState = "rest";
    }

    function animate() {
      frame = 0;
      let moving = false;
      pointer.engagement *= pointer.inside ? 0.9 : 0.78;
      dots.forEach((dot) => {
        const x = dot.x - pointer.x;
        const y = dot.y - pointer.y;
        const distance = Math.hypot(x, y) || 1;
        const influence = pointer.inside && distance < 180 ? (1 - distance / 180) ** 2 * pointer.engagement : 0;
        const targetX = x / distance * 130 * influence;
        const targetY = y / distance * 130 * influence;
        dot.dx += (targetX - dot.dx) * 0.18;
        dot.dy += (targetY - dot.dy) * 0.18;
        if (Math.abs(targetX - dot.dx) + Math.abs(targetY - dot.dy) > 0.04 || Math.abs(dot.dx) + Math.abs(dot.dy) > 0.05) moving = true;
      });
      draw();
      if (moving || pointer.engagement > 0.02) {
        canvas.dataset.dotState = pointer.inside && pointer.engagement > 0.08 ? "active" : "settling";
        frame = window.requestAnimationFrame(animate);
      } else {
        pointer.engagement = 0;
        canvas.dataset.dotState = "rest";
      }
    }

    function start() {
      if (!frame) frame = window.requestAnimationFrame(animate);
    }

    surface.addEventListener("pointermove", (event) => {
      if (reduceMotion.matches || !finePointer.matches || width <= 768) return;
      const bounds = surface.getBoundingClientRect();
      const now = performance.now();
      pointer.x = event.clientX - bounds.left;
      pointer.y = event.clientY - bounds.top;
      const elapsed = Math.max(16, now - pointer.lastTime);
      const speed = Math.hypot(pointer.x - pointer.lastX, pointer.y - pointer.lastY) / elapsed;
      pointer.engagement = Math.max(pointer.engagement, Math.min(1, speed / 0.8));
      pointer.lastX = pointer.x;
      pointer.lastY = pointer.y;
      pointer.lastTime = now;
      pointer.inside = true;
      start();
    });
    surface.addEventListener("pointerleave", () => {
      pointer.inside = false;
      start();
    });
    if (window.ResizeObserver) new ResizeObserver(resize).observe(surface);
    else window.addEventListener("resize", resize, { passive: true });
    reduceMotion.addEventListener?.("change", () => {
      pointer.inside = false;
      pointer.engagement = 0;
      dots.forEach((dot) => {
        dot.dx = 0;
        dot.dy = 0;
      });
      draw();
      canvas.dataset.dotState = "rest";
    });
    resize();
  }

  function bindUpdateBubble() {
    const slot = $("[data-update-bubble-slot]");
    const bubble = $("[data-update-bubble]");
    const glare = $("[data-update-glare]");
    const tail = $(".turbo-update-bubble__tail");
    const gradient = $("#turbo-update-tail-glare-gradient");
    if (!slot || !bubble || !glare || !tail || !gradient) return;
    bindTiltBubble({ bubble, hitArea: slot, glare, tail, gradient, hitAreaTopInset: 16 });
  }

  function bindTiltBubble({ bubble, hitArea = bubble, glare, tail, gradient, hitAreaTopInset = 0, hitAreaBottomInset = 0, maxTiltDegrees = 14 }) {
    if (!bubble || !hitArea) return;
    const reducedMotion = window.matchMedia?.("(prefers-reduced-motion: reduce)");
    const hasGlareEffect = Boolean(glare || (tail && gradient) || bubble.dataset.tiltGlare === "true");
    const target = { x: 0, y: 0, scale: 1, glareX: 50, glareY: 50, tailX: 12, tailY: 8, tailGlareX: 50, tailGlareY: 50 };
    const current = { ...target };
    let frame = 0;
    let active = false;
    let lastPointer = null;
    const inside = (clientX, clientY) => {
      const rect = hitArea.getBoundingClientRect();
      return rect.width > 0 && clientX >= rect.left && clientX <= rect.right && clientY >= rect.top - hitAreaTopInset && clientY <= rect.bottom + hitAreaBottomInset;
    };
    const schedule = () => {
      if (!frame) frame = window.requestAnimationFrame(tick);
    };
    function tick() {
      frame = 0;
      current.x += (target.x - current.x) * 0.16;
      current.y += (target.y - current.y) * 0.16;
      current.scale += (target.scale - current.scale) * 0.16;
      current.glareX += (target.glareX - current.glareX) * 0.16;
      current.glareY += (target.glareY - current.glareY) * 0.16;
      current.tailX += (target.tailX - current.tailX) * 0.16;
      current.tailY += (target.tailY - current.tailY) * 0.16;
      current.tailGlareX += (target.tailGlareX - current.tailGlareX) * 0.16;
      current.tailGlareY += (target.tailGlareY - current.tailGlareY) * 0.16;
      if (!reducedMotion?.matches) {
        bubble.style.transform = `perspective(800px) rotateX(${current.y}deg) rotateY(${current.x}deg) scale(${current.scale})`;
        if (hasGlareEffect) {
          bubble.style.setProperty("--tilt-glare-x", `${current.glareX}%`);
          bubble.style.setProperty("--tilt-glare-y", `${current.glareY}%`);
          bubble.style.setProperty("--tilt-glare-opacity", active ? "1" : "0");
          bubble.style.setProperty("--tilt-tail-glare-x", `${current.tailGlareX}%`);
          bubble.style.setProperty("--tilt-tail-glare-y", `${current.tailGlareY}%`);
          if (gradient && tail) {
            gradient.setAttribute("cx", String(current.tailX));
            gradient.setAttribute("cy", String(current.tailY));
          }
          if (glare) glare.style.opacity = active ? "1" : "0";
        }
      }
      if (active || Math.abs(target.x - current.x) > 0.05 || Math.abs(target.y - current.y) > 0.05 || Math.abs(target.scale - current.scale) > 0.001) schedule();
    }
    const applyPointer = (clientX, clientY) => {
      if (hitArea.hidden || reducedMotion?.matches) return;
      const cardRect = bubble.getBoundingClientRect();
      const tailRect = tail?.getBoundingClientRect();
      const x = Math.max(0, Math.min(1, (clientX - cardRect.left) / cardRect.width));
      const y = Math.max(0, Math.min(1, (clientY - cardRect.top) / cardRect.height));
      active = true;
      target.scale = 1.025;
      target.x = (x - 0.5) * maxTiltDegrees;
      target.y = (0.5 - y) * maxTiltDegrees;
      target.glareX = x * 100;
      target.glareY = y * 100;
      target.tailGlareX = tailRect ? Math.max(0, Math.min(100, ((clientX - tailRect.left) / tailRect.width) * 100)) : 50;
      target.tailGlareY = tailRect ? Math.max(0, Math.min(100, ((clientY - tailRect.top) / tailRect.height) * 100)) : 50;
      target.tailX = tailRect ? Math.max(0, Math.min(24, ((clientX - tailRect.left) / tailRect.width) * 24)) : 12;
      target.tailY = tailRect ? Math.max(0, Math.min(16, ((clientY - tailRect.top) / tailRect.height) * 16)) : 8;
      schedule();
    };
    const reset = () => {
      active = false;
      target.x = 0; target.y = 0; target.scale = 1;
      target.glareX = 50; target.glareY = 50; target.tailX = 12; target.tailY = 8; target.tailGlareX = 50; target.tailGlareY = 50;
      if (hasGlareEffect) {
        bubble.style.setProperty("--tilt-glare-opacity", "0");
        if (gradient && tail) {
          gradient.setAttribute("cx", "12"); gradient.setAttribute("cy", "8");
        }
        if (glare) glare.style.opacity = "0";
      }
      schedule();
    };
    const handleMove = (event) => {
      if (event.pointerType === "touch" || reducedMotion?.matches) return;
      lastPointer = { x: event.clientX, y: event.clientY };
      if (inside(event.clientX, event.clientY)) applyPointer(event.clientX, event.clientY);
      else reset();
    };
    document.addEventListener("pointermove", handleMove, { passive: true });
    document.addEventListener("pointerleave", reset, { passive: true });
    reducedMotion?.addEventListener?.("change", () => {
      if (reducedMotion.matches) { reset(); bubble.style.transform = "none"; }
      else if (lastPointer && inside(lastPointer.x, lastPointer.y)) applyPointer(lastPointer.x, lastPointer.y);
    });
  }

  function bindImagePreferences() {
    const dialog = document.getElementById?.("image-settings-dialog");
    const form = dialog?.querySelector?.("form");
    const opener = $("[data-image-settings-open]");
    if (!form || !opener) return;
    const fields = form.elements;
    const error = form.querySelector("[role='alert']");
    const cacheButton = form.querySelector("[data-image-cache-clear]");
    const defaults = { mode: "lossless", minBytes: 0, maxSide: 2048, quality: 85, format: "auto", cacheTtlMinutes: 15 };
    function drawCache() {
      const count = state.imageCacheEntries || 0;
      form.querySelector("[data-image-cache-summary]").textContent = "图片缓存：" + count + " 项 · " + telemetry.formatBytes(state.imageCacheBytes || 0);
      cacheButton.disabled = !count;
    }
    function syncFields() {
      const lossy = fields.mode.value === "lossy";
      form.querySelectorAll("[data-image-lossy]").forEach(row => { row.hidden = !lossy; });
      form.querySelector("[data-image-mode-hint]").textContent = lossy ? "可按最长边缩小图片，并调整输出格式和质量。" : "保留全部像素。上游支持时，将 PNG 和静态 GIF 转为 WebP。";
      fields.maxSide.disabled = fields.format.disabled = !lossy;
      fields.quality.disabled = !lossy || fields.format.value === "png";
      form.querySelector("[data-image-quality]").hidden = fields.quality.disabled;
      form.querySelector("[data-image-quality-value]").value = fields.quality.value;
      fields.minAmount.setCustomValidity("");
    }
    cacheButton.addEventListener("click", async () => {
      cacheButton.disabled = true;
      try { if (invoke) applyStatus(await invoke("clear_image_cache")); }
      catch (err) { error.textContent = String(err); }
      finally { drawCache(); }
    });
    opener.addEventListener("click", () => {
      const settings = { ...defaults, ...state.imageCompression };
      for (const name of ["mode", "maxSide", "format", "quality", "cacheTtlMinutes"]) fields[name].value = String(settings[name]);
      const bytes = settings.minBytes ?? 0;
      const scale = bytes === 0 ? 1000 : [1000000, 1000, 1].find(unit => bytes % unit === 0);
      fields.sizeUnit.value = String(scale);
      fields.minAmount.value = String(bytes / scale);
      drawCache(); error.textContent = ""; syncFields(); dialog.showModal(); fields.mode.focus();
    });
    dialog.addEventListener("close", () => opener.focus());
    form.addEventListener("input", syncFields);
    form.addEventListener("change", syncFields);
    form.querySelector("[data-image-cancel]").addEventListener("click", () => dialog.close());
    form.addEventListener("submit", async event => {
      event.preventDefault();
      const total = fields.minAmount.valueAsNumber * Number(fields.sizeUnit.value);
      const minBytes = Math.round(total);
      if (!Number.isSafeInteger(minBytes) || Math.abs(total - minBytes) > 1e-7 || minBytes < 0 || minBytes > 0xffffffff) {
        fields.minAmount.setCustomValidity("请输入换算后为整数字节、且不超过 4,294,967,295 B 的大小。");
      }
      if (!form.reportValidity()) return;
      const submit = form.querySelector("[type='submit']");
      if (submit.disabled) return;
      const saved = state.imageCompression || defaults;
      const settings = {
        mode: fields.mode.value,
        minBytes,
        maxSide: fields.maxSide.disabled ? saved.maxSide : fields.maxSide.valueAsNumber,
        quality: fields.quality.disabled ? saved.quality : Number(fields.quality.value),
        format: fields.format.value,
        cacheTtlMinutes: fields.cacheTtlMinutes.valueAsNumber,
      };
      submit.disabled = true;
      try {
        if (invoke) applyStatus(await invoke("set_image_compression", { settings }));
        else { state.imageCompression = settings; renderState(); }
        dialog.close();
      } catch (err) { error.textContent = "设置未保存：" + String(err); }
      finally { submit.disabled = false; }
    });
  }

  function init() {
    bindImagePreferences();
    window.TurboCatalogDifferences?.bind({
      dialog: $("#catalog-differences-dialog"), invoke, getModels: catalogModels, hasDraft: () => modelSettingsDirty() || editorDraftDirty(),
      onSaved(catalog, count) {
        catalogMutationVersion += 1;
        editorDraft = null; editorOriginal = null; editorDraftKey = "";
        const draft = catalogDraft;
        const previousModels = state.catalog.models;
        state.catalog = catalog;
        catalogDraft = draft ? mergeSavedModelIntoListDraft(catalog.models, draft, previousModels) : null;
        modelCatalogActionMessage = "已保存 " + count + " 项差异选择。";
        renderState();
      },
    });
    state.tab = readTab();
    state.configView = readConfigView();
    syncLiveRequests();
    const editorDialog = $("[data-model-editor]");
    const advancedEditor = editorDialog?.querySelector?.(".b-model-editor__advanced");
    advancedEditor?.addEventListener?.("toggle", () => {
      if (!advancedEditor.open) return;
      const firstField = advancedEditor.querySelector?.(".b-model-editor__advanced-body > .b-model-editor__field");
      const reveal = () => firstField?.scrollIntoView?.({ block: "nearest", behavior: "auto" });
      if (typeof window.requestAnimationFrame === "function") window.requestAnimationFrame(reveal);
      else reveal();
    });
    editorDialog?.addEventListener?.("cancel", () => {
      if (editorDraft) editorDraft = readModelEditor();
    });
    $("[data-upstream-dialog]")?.addEventListener?.("cancel", () => closeUpstreamDialog());
    const terminal = $(".c-terminal__window");
    terminal?.addEventListener("scroll", () => {
      liveTailFollowing = terminal.scrollHeight - terminal.scrollTop - terminal.clientHeight <= LIVE_TAIL_THRESHOLD_PX;
      if (liveTailFollowing) unseenLiveRequests = 0;
      renderLiveFollow();
    }, { passive: true });
    document.addEventListener("click", (event) => {
      if (!event.target?.closest?.("[data-upstream-trigger]")) upstreamClickTimes = [];
      const configView = event.target.closest?.('[data-config-view][role="tab"]');
      if (configView) {
        selectConfigView(configView.dataset.configView, { focus: true });
        return;
      }
      const upstreamClose = event.target.closest?.("[data-upstream-dialog-close]");
      if (upstreamClose) {
        closeUpstreamDialog();
        return;
      }
      const upstreamCandidate = event.target.closest?.("[data-upstream-candidate]");
      if (upstreamCandidate) {
        const field = $("[data-upstream-field]");
        if (field) {
          field.value = upstreamCandidate.dataset.upstreamCandidate || "";
          field.focus?.();
          field.select?.();
        }
        return;
      }
      const persistKey = event.target.closest?.('[data-action="persist-api-key"]');
      if (persistKey) {
        const key = String($('[data-upstream-key-field]')?.value || '').trim();
        if (invoke) void invoke('persist_api_key', { apiKey: key }).then(applyStatus);
        else applyPreviewAction('persist_api_key', { apiKey: key });
        return;
      }
      const upstreamSave = event.target.closest?.('[data-action="save-upstream"]');
      if (upstreamSave) {
        void saveUpstreamOverride();
        return;
      }
      const upstreamTrigger = event.target?.closest?.("[data-upstream-trigger]");
      if (upstreamTrigger) {
        registerUpstreamClick(upstreamTrigger, event.timeStamp);
        return;
      }
      const dialogClose = event.target.closest?.("[data-model-dialog-close]");
      if (dialogClose) {
        const dialog = dialogClose.dataset.modelDialogClose === "discovery" ? $("[data-model-discovery]") : $("[data-model-editor]");
        closeModelDialog(dialog);
        return;
      }
      const editButton = event.target.closest?.("[data-model-edit]");
      if (editButton) {
        const row = editButton.closest?.("[data-model-slug]");
        const model = catalogModels().find((candidate) => candidate.slug === row?.dataset.modelSlug);
        if (model) openModelEditor(model, "edit");
        return;
      }
      const copyButton = event.target.closest?.("[data-model-copy]");
      if (copyButton) {
        const row = copyButton.closest?.("[data-model-slug]");
        const model = catalogModels().find((candidate) => candidate.slug === row?.dataset.modelSlug);
        if (model) {
          const copy = cloneModel(model);
          copy.slug = "";
          copy.displayName = (copy.displayName || copy.slug) + " 副本";
          copy.fieldSources = { ...(copy.fieldSources || {}), slug: "用户", displayName: "用户" };
          openModelEditor(copy, "copy", model.slug);
        }
        return;
      }
      const contextPreset = event.target.closest?.("[data-model-context-preset]");
      if (contextPreset) {
        const field = modelEditorElement('[data-model-field="context-window"]');
        if (!field) return;
        field.value = contextPreset.dataset.modelContextPreset;
        markEditorFieldTouched(field);
        renderEditorContextHint(true);
        return;
      }
      const editorAction = event.target.closest?.("[data-model-editor-action]");
      if (editorAction?.dataset.modelEditorAction === "save") {
        void saveModelEditor();
        return;
      }
      if (editorAction?.dataset.modelEditorAction === "undo") {
        undoModelEditor();
        return;
      }
      const importButton = event.target.closest?.("[data-model-import]");
      if (importButton) {
        void importDiscoveredModel(importButton.dataset.modelImport);
        return;
      }
      const visibilityButton = event.target.closest?.("[data-model-visibility-toggle]");
      if (visibilityButton) {
        const row = visibilityButton.closest?.("[data-model-slug]");
        const model = catalogModels().find((candidate) => candidate.slug === row?.dataset.modelSlug);
        if (model) {
          model.visibility = model.visibility === "list" ? "hide" : "list";
          syncVisibilityButton(visibilityButton, model);
          renderedModelCatalogMarkup = modelCatalogMarkup();
          renderControls();
        }
        return;
      }
      const transportButton = event.target.closest?.("[data-model-transport]");
      if (transportButton) {
        const row = transportButton.closest?.("[data-model-slug]");
        const policies = policyModels();
        const transport = transportButton.dataset.modelTransport === "http" ? "http" : "auto";
        if (row?.dataset.modelSlug && transport === "http") policies[row.dataset.modelSlug] = "http";
        else if (row?.dataset.modelSlug) delete policies[row.dataset.modelSlug];
        syncTransportButtons(row, transport);
        renderModelCatalog();
        renderControls();
        return;
      }
      const action = event.target.closest?.("[data-action]");
      if (action) void handleAction(action.dataset.action, action);
      if (routeResetOpen && !event.target.closest?.("[data-route-reset], [data-route-reset-popover]")) setRouteResetOpen(false);
      if (pendingDeleteSlug && !event.target.closest?.("[data-model-delete], [data-model-delete-popover]")) closeModelDeletePopover();
      if (aiCoveBubbleOpen && !event.target.closest?.("[data-ai-cove-popover]")) setAiCoveBubbleOpen(false);
      const tab = event.target.closest?.("[data-tab]");
      if (tab) selectTab(tab.dataset.tab);
    });
    document.addEventListener("pointerover", (event) => {
      const trigger = event.target.closest?.(".c-transport__detail");
      if (trigger) openNetworkTooltip(trigger);
      const connectionTrigger = event.target.closest?.(".c-connection-chip, .c-connection-session__summary");
      if (connectionTrigger) openConnectionHoverCard(connectionTrigger);
    });
    document.addEventListener("pointerout", (event) => {
      if (activeNetworkTooltip) {
        const { trigger, tooltip } = activeNetworkTooltip;
        const leaving = trigger.contains(event.target) || tooltip.contains(event.target);
        const staying = trigger.contains(event.relatedTarget) || tooltip.contains(event.relatedTarget);
        if (leaving && !staying) closeNetworkTooltip(trigger);
      }
      const connectionTrigger = event.target.closest?.(".c-connection-chip, .c-connection-session__summary");
      if (connectionTrigger && !connectionTrigger.contains?.(event.relatedTarget)) closeConnectionHoverCardFor(connectionTrigger);
    });
    window.addEventListener("resize", () => {
      if (activeNetworkTooltip) positionNetworkTooltip(activeNetworkTooltip.trigger);
      positionConnectionHoverCard();
      if (routeResetOpen) positionRouteResetPopover();
      if (pendingDeleteSlug) positionRouteResetPopover(modelDeleteTrigger, $("[data-model-delete-popover]"));
    }, { passive: true });
    document.addEventListener("scroll", positionConnectionHoverCard, { passive: true, capture: true });
    document.addEventListener("keydown", (event) => {
      const upstreamTrigger = event.target?.closest?.("[data-upstream-trigger]");
      if (upstreamTrigger && ["Enter", " "].includes(event.key)) {
        event.preventDefault();
        registerUpstreamClick(upstreamTrigger, event.timeStamp);
        return;
      }
      if (activeNetworkTooltip && activeNetworkTooltip.trigger === event.target) {
        const { tooltip } = activeNetworkTooltip;
        if (tooltip.matches?.(".c-request-detail") && tooltip.scrollHeight > tooltip.clientHeight) {
          const step = { ArrowUp: -32, ArrowDown: 32, PageUp: -tooltip.clientHeight, PageDown: tooltip.clientHeight, Home: -tooltip.scrollHeight, End: tooltip.scrollHeight }[event.key];
          if (typeof step === "number") {
            event.preventDefault();
            tooltip.scrollTop += step;
            return;
          }
        }
      }
      if (event.key === "Escape" && activeNetworkTooltip) {
        closeNetworkTooltip();
        return;
      }
      if (event.key === "Escape" && aiCoveBubbleOpen) {
        setAiCoveBubbleOpen(false, { restoreFocus: true });
        return;
      }
      if (event.key === "Escape" && connectionPanelOpen) {
        setConnectionPanelOpen(false);
        return;
      }
      if (event.key === "Escape" && routeResetOpen) {
        setRouteResetOpen(false, { restoreFocus: true });
        return;
      }
      if (event.key === "Escape" && pendingDeleteSlug) {
        closeModelDeletePopover({ restoreFocus: true });
        return;
      }
      const chartSlot = event.target.closest?.(".c-bar-slot");
      if (chartSlot && handleChartKeydown(event, chartSlot)) return;
      const tab = event.target.closest?.("[data-tab]");
      if (tab) handleTabKeydown(event, tab);
      const configView = event.target.closest?.('[data-config-view][role="tab"]');
      if (configView) handleConfigViewKeydown(event, configView);
    });
    document.addEventListener("focusin", (event) => {
      const networkTrigger = event.target.closest?.(".c-transport__detail");
      if (networkTrigger) openNetworkTooltip(networkTrigger);
      const connectionTrigger = event.target.closest?.(".c-connection-chip, .c-connection-session__summary");
      if (connectionTrigger) openConnectionHoverCard(connectionTrigger);
      const chartSlot = event.target.closest?.(".c-bar-slot");
      if (!chartSlot) return;
      const slots = Array.from(all("[data-stat-bars] .c-bar-slot"));
      const index = slots.indexOf(chartSlot);
      if (index >= 0) activeChartIndex = index;
    });
    document.addEventListener("focusout", (event) => {
      const trigger = event.target.closest?.(".c-transport__detail");
      if (trigger && !trigger.contains?.(event.relatedTarget)) closeNetworkTooltip(trigger);
      const connectionTrigger = event.target.closest?.(".c-connection-chip, .c-connection-session__summary");
      if (connectionTrigger && !connectionTrigger.contains?.(event.relatedTarget)) closeConnectionHoverCardFor(connectionTrigger);
    });
    document.addEventListener("change", (event) => {
      /*
      if (event.target.matches?.("[data-model-fast]")) {
        void setModelFast(event.target);
        return;
      }
      */
      markEditorFieldTouched(event.target);
      if (event.target.matches?.("[data-filter]")) renderStatistics();
      if (event.target.matches?.("[data-model-effort]")) syncEditorReasoningOptions();
    });
    document.addEventListener("input", (event) => {
      markEditorFieldTouched(event.target);
      if (event.target.matches?.('[data-model-discovery-filter]')) {
        discoveryQuery = event.target.value.trim().toLowerCase();
        renderDiscoveredModels();
      }
      if (["context-window", "slug"].includes(event.target.dataset?.modelField)) renderEditorContextHint(true);
    });
    document.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      const handle = event.target.closest?.("[data-model-drag-handle]");
      if (!handle || handle.disabled || state.catalog?.problem) return;
      const row = handle?.closest?.("[data-model-slug]");
      if (!row) return;
      catalogPointerDrag = {
        pointerId: event.pointerId,
        startX: event.clientX,
        startY: event.clientY,
        handle,
        slug: row.dataset.modelSlug,
        active: false,
        targetSlug: "",
      };
      handle.setPointerCapture?.(event.pointerId);
      event.preventDefault();
    });
    document.addEventListener("pointermove", (event) => {
      const drag = catalogPointerDrag;
      if (!drag || event.pointerId !== drag.pointerId) return;
      if (!drag.active && Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) > 4) {
        drag.active = true;
        draggedCatalogSlug = drag.slug;
        catalogRows().find((row) => row.dataset.modelSlug === drag.slug)?.classList?.add?.("is-dragging");
      }
      if (!drag.active) return;
      event.preventDefault();
      const pointed = document.elementFromPoint?.(event.clientX, event.clientY);
      const target = pointed?.closest?.("[data-model-slug]") || event.target.closest?.("[data-model-slug]");
      const rows = catalogRows();
      drag.targetSlug = target?.dataset.modelSlug === drag.slug ? "" : target?.dataset.modelSlug || "";
      rows.forEach((row) => row.classList?.toggle?.("is-drop-target", row.dataset.modelSlug === drag.targetSlug));
    });
    document.addEventListener("pointerup", (event) => {
      const drag = catalogPointerDrag;
      if (!drag || event.pointerId !== drag.pointerId) return;
      if (!drag.active) {
        catalogPointerDrag = null;
        return;
      }
      const changed = commitCatalogReorder(drag.slug, drag.targetSlug);
      drag.handle?.releasePointerCapture?.(event.pointerId);
      clearCatalogDragState();
      if (changed) {
        renderModelCatalog(true);
        renderControls();
      }
    });
    document.addEventListener("pointercancel", (event) => {
      if (catalogPointerDrag?.pointerId === event.pointerId) {
        catalogPointerDrag.handle?.releasePointerCapture?.(event.pointerId);
        clearCatalogDragState();
      }
    });
    document.addEventListener("dragstart", (event) => {
      const handle = event.target.closest?.("[data-model-drag-handle]");
      if (!handle || handle.disabled || state.catalog?.problem) return;
      const row = handle?.closest?.("[data-model-slug]");
      if (!row) return;
      draggedCatalogSlug = row.dataset.modelSlug;
      draggedCatalogTargetSlug = "";
      row.classList?.add?.("is-dragging");
      event.dataTransfer?.setData("text/plain", draggedCatalogSlug);
      if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
    });
    document.addEventListener("dragover", (event) => {
      if (!draggedCatalogSlug) return;
      const target = event.target.closest?.("[data-model-slug]");
      if (!target) return;
      event.preventDefault();
      const rows = Array.from(target.parentNode?.children || []);
      const source = rows.find((row) => row.dataset?.modelSlug === draggedCatalogSlug);
      if (!source) return;
      draggedCatalogTargetSlug = target === source ? "" : target.dataset.modelSlug;
      rows.forEach((row) => row.classList?.toggle?.("is-drop-target", row === target && row !== source));
      if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
    });
    document.addEventListener("drop", (event) => {
      const target = event.target.closest?.("[data-model-slug]");
      if (!draggedCatalogSlug) return;
      event.preventDefault();
      if (!target || target.dataset.modelSlug === draggedCatalogSlug) return;
      if (commitCatalogReorder(draggedCatalogSlug, target.dataset.modelSlug)) {
        clearCatalogDragState();
        renderModelCatalog(true);
        renderControls();
      }
    });
    document.addEventListener("dragend", () => {
      clearCatalogDragState();
    });
    window.addEventListener("popstate", () => {
      state.configView = readConfigView();
      selectTab(readTab(), { updateUrl: false });
      renderConfigView();
      syncSkillsActivation();
    });
    document.addEventListener("visibilitychange", () => {
      startStatusPolling();
      if (!document.hidden && invoke) {
        capabilityRefreshPending = true;
        void refreshStatus();
        void checkUpdatesOncePerDay();
      }
      syncSkillsActivation();
    });
    bindConnectionDock();
    bindDotField();
    bindUpdateBubble();
    bindTiltBubble({ bubble: $("[data-route-reset-popover]"), hitArea: $("[data-route-reset-popover]"), tail: $(".c-route-reset-popover__tail"), gradient: $("#turbo-update-tail-glare-gradient"), glare: null, hitAreaTopInset: 12, hitAreaBottomInset: 12 });
    bindTiltBubble({ bubble: $("[data-model-delete-popover]"), hitArea: $("[data-model-delete-popover]"), maxTiltDegrees: 14 });
    all("[data-tilt-only]").forEach((bubble) => bindTiltBubble({ bubble, hitArea: bubble, maxTiltDegrees: 7 }));
    renderTab();
    renderState();
    renderConnectionInspector();
    updateUrl();
    syncSkillsActivation();
    if (invoke) {
      bindCapabilityEvents();
      void (async () => {
        await refreshStatus();
        await checkUpdatesOncePerDay();
      })();
      startStatusPolling();
    }
  }

  if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init, { once: true });
  else init();
})();
