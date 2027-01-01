(() => {
  "use strict";
  function requestsFor(rows, revision, targets) {
    if (!rows.length) throw new Error("请先选择一个模型。");
    const upstreamId = "ai-cove";
    if (rows.some((row) => row.upstreamId !== upstreamId)) throw new Error("只能应用 AI Cove 的模型。");
    return targets.map((target) => ({
      ...target,
      upstreamId,
      revision,
      modelIds: rows.map((row) => row.candidateId),
    }));
  }
  function matchedOperation(event, model) {
    const path = event.path;
    switch (model.apiFormat) {
      case "openai_responses":
        return ["/v1/responses", "/codex/responses", "/v1/codex/responses"].includes(path);
      case "openai_chat":
        return path === "/v1/chat/completions";
      case "anthropic":
        return path === "/v1/messages";
      case "gemini_native":
        return ["generateContent", "streamGenerateContent"].some(
          (op) => path === "/v1beta/models/" + model.rawModelId + ":" + op,
        );
      default:
        return false;
    }
  }
  function verification(target, events) {
    const models = target.selection.models;
    const matched = models.filter(
      (m) =>
        target.active &&
        events.some((event) => {
          const source = event.origin;
          return (
            source?.targetId === target.id &&
            source.version === target.version &&
            source.agent === target.selection.agent &&
            event.model === m.rawModelId &&
            source.apiFormat === m.apiFormat &&
            matchedOperation(event, m) &&
            ["success", "fallback"].includes(event.result) &&
            ((event.status >= 200 && event.status < 300) ||
              (event.status === 101 &&
                event.transport === "WS" &&
                event.route === "hybridWs" &&
                event.result === "success"))
          );
        }),
    ).length;
    return { matched, total: models.length };
  }
  function isManaged(app, targets) {
    return Boolean(
      app &&
        (app.native?.providers?.some((row) => row.route === "turbo") ||
          targets.some((t) => t.selection.agent === app.id && (t.active || t.attached))),
    );
  }
  const deferredAgents = new Set(["claude-desktop", "gemini", "copilot", "codebuddy", "qoder"]);
  const released = (app) => !deferredAgents.has(app.id);
  function nativeModels(app) {
    const models = new Map();
    const existing = (rawModelId, apiFormat) => ({
      rawModelId,
      displayName: rawModelId,
      apiFormat,
      upstreamId: "ai-cove",
      source: "client",
    });
    for (const provider of app.native?.providers || []) {
      for (const id of provider.models) {
        const api = Object.hasOwn(provider.formats || {}, id) ? provider.formats[id] : null;
        const saved = models.get(id) || existing(id, api);
        if (saved.apiFormat !== api) saved.apiFormat = null;
        const effort = Object.hasOwn(provider.reasoningByModel || {}, id) && provider.reasoningByModel[id];
        if (effort?.reasoningLevels?.length) {
          // Duplicate models only advertise levels shared by their sources.
          saved.reasoningLevels = saved.reasoningLevels
            ? saved.reasoningLevels.filter((level) => effort.reasoningLevels.includes(level))
            : effort.reasoningLevels;
          const preferred = saved.reasoning === undefined || saved.reasoning === effort.reasoning
            ? effort.reasoning : null;
          saved.reasoning = saved.reasoningLevels.includes(preferred) ? preferred : null;
        }
        models.set(id, saved);
      }
    }
    // Some clients store the selected model separately from the provider's model list.
    const primary = app.native?.defaultModel;
    if (primary && !models.has(primary)) models.set(primary, existing(primary, null));
    if (primary && app.native.missingDefault) models.get(primary).missing = true;
    return [...models.values()];
  }
  function orderedModels(models, catalog, selection) {
    const order = selection?.customOrder ? selection.models : catalog;
    const ranks = new Map(order.map((m, index) => [m.rawModelId, index]));
    const rank = (m) => ranks.get(m.rawModelId) ?? order.length;
    return [...models].sort((a, b) => rank(a) - rank(b));
  }
  function detectionOnly(app, targets) {
    return app.id === "agy" && !isManaged(app, targets);
  }
  function modelGroups(app, targets, catalog) {
    const assignments = targets.filter((target) => target.selection.agent === app.id);
    const configured = new Map(nativeModels(app).map((model) => [model.rawModelId, model]));
    let defaultModel = app.native?.defaultModel || app.inheritedDefault;
    let customOrder;
    for (const { selection, active, attached } of assignments) {
      if ((!active && !attached) || selection.upstreamId !== "ai-cove") continue;
      if (selection.customOrder && !selection.project) customOrder = selection;
      for (const model of selection.models) {
        const previous = configured.get(model.rawModelId);
        const apiFormat = previous && previous.apiFormat !== model.apiFormat ? null : model.apiFormat;
        const row = { ...model, apiFormat };
        if (!model.reasoningLevels?.length && previous?.reasoningLevels?.length) {
          row.reasoningLevels = previous.reasoningLevels;
          row.reasoning = previous.reasoning;
        }
        configured.set(model.rawModelId, row);
        if (selection.defaultId && selection.defaultId === model.candidateId && !selection.project)
          defaultModel = model.rawModelId;
      }
    }
    const rows = orderedModels(configured.values(), catalog, customOrder);
    const existing = new Set(catalog.map((row) => row.rawModelId));
    return {
      assignments,
      defaultModel,
      configured: rows,
      additions: rows.filter((row) => !row.missing && !existing.has(row.rawModelId)),
      available: catalog.filter((row) => !configured.has(row.rawModelId)),
    };
  }
  function managedModels(state) {
    if (!state) return [];
    const models = new Map();
    const collect = (rows, bindingVersion, httpOnlyRoute) => {
      for (const row of rows) {
        const key = JSON.stringify([row.rawModelId, row.apiFormat, bindingVersion, httpOnlyRoute]);
        const model = { ...row };
        if (bindingVersion) model.bindingVersion = bindingVersion;
        if (httpOnlyRoute) model.httpOnlyRoute = true;
        models.set(key, model);
      }
    };
    for (const target of state.targets) {
      if (target.active) collect(target.selection.models, target.version, target.selection.websockets === false);
    }
    for (const app of state.agents) {
      const providers = app.native?.providers?.filter((p) => p.route === "turbo");
      if (providers?.length) {
        collect(nativeModels({ native: { ...app.native, providers } }), app.nativeVersion, Boolean(app.id && app.id !== "codex"));
      }
    }
    return [...models.values()];
  }
  if (typeof module !== "undefined") {
    module.exports = { requestsFor, verification, isManaged, nativeModels, modelGroups, detectionOnly, managedModels, matchedOperation, released };
    return;
  }
  const list = window.TurboCandidates;
  const names = Object.create(null);
  const roles = {
    codex: { review: "审查", subagent: "子智能体" },
    opencode: { plan: "Plan", build: "Build" },
    claude: { sonnet: "Sonnet", haiku: "Haiku", opus: "Opus", fable: "Fable", subagent: "子智能体" },
  };
  const esc = (text) =>
    String(text ?? "").replace(
      /[&<>"']/g,
      (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[c],
    );
  const button = (action, label, kind = "", id = "") =>
    `<button type="button" class="rt-button ${kind}" data-rt="${action}" data-id="${esc(id)}">${esc(label)}</button>`;
  const option = (id, label, current) =>
    `<option value="${esc(id)}"${current === id ? " selected" : ""}>${esc(label)}</option>`;
  const formatOptions = (current, empty = "待选择") =>
    option("", empty, current) +
    Object.entries(list.formats)
      .map(([id, label]) => option(id, label, current))
      .join("");
  const submit = (label, style = "primary") =>
    `<button class="rt-button ${style}" type="submit">${esc(label)}</button>`;
  const title = (name, note, actions = "") =>
    `<header class="rt-header"><div><h2>${name}</h2><p>${note}</p></div><div class="rt-actions">${actions}</div></header>`;
  const tag = (label, style = "") => `<span class="rt-tag ${style}">${esc(label)}</span>`;
  function bind({ invoke, bindFilterReset, candidateRow, openModelEditor, renderCodexStatus, navigate, onAgentsReady }) {
    const catalog = document.querySelector("[data-routing-catalog]");
    if (!catalog) return;
    const agents = document.querySelector("[data-routing-agents]");
    const setup = document.querySelector("[data-cove-setup]");
    const vault = document.querySelector("[data-vault-access]");
    const keyNote = () =>
      (state.privateKeyFile
        ? "密钥在本机加密保存，同一 macOS 用户下的程序可能读取主密钥。"
        : "密钥由系统凭据库保护。") +
      "能连接 Turbo 本机端口的程序都可使用已保存密钥的额度。";
    let dialog = document.querySelector("#routing-dialog");
    const parents = [];
    const notice = document.querySelector("[data-routing-notice]");
    const noticeMessage = notice.querySelector("[data-notice-message]");
    let noticeTimer;
    const modelEditor = document.querySelector("[data-model-editor]");
    modelEditor.querySelector('[name="apiFormat"]').innerHTML = formatOptions(null);
    const checked = new Set();
    const filters = { query: "", endpoint: "", agent: "" };
    let state,
      recent = [],
      managed,
      usageIndex,
      busy = false,
      selecting = false,
      onSubmit,
      requestVersion = 0,
      activeView;
    const selected = () => state.catalog.models.filter((row) => checked.has(row.candidateId));
    const client = (id) => state.agents.find((a) => a.id === id);
    const connected = (id) => isManaged(client(id), state.targets);
    const editable = (app) => !detectionOnly(app, state.targets);
    const groupsFor = (app) => modelGroups(app, state.targets, state.catalog.models);
    const detected = (app) => app.installed || app.detected;
    const availableAgents = () => state.agents.filter(released);
    const visibleAgents = () =>
      availableAgents()
        .filter((app) => app.visible !== false)
        .sort(
          (a, b) =>
            Number(Boolean(detected(b) || connected(b.id))) - Number(Boolean(detected(a) || connected(a.id))),
        );
    const icon = (app, alt = "") =>
      `<img class="rt-agent-icon" data-brand="${esc(app.id)}" alt="${esc(alt)}" width="24" height="24" src="./assets/agents/${esc(app.icon)}">`;
    const appTitle = (app) => `<span class="rt-app-title">${icon(app)}<b>${esc(app.name)}</b></span>`;
    const find = (id) => state.catalog.models.find((row) => row.candidateId === id);
    const sourceName = (id) => (id === "ai-cove" ? "AI Cove" : "旧版配置");
    const ui = (selector, root = dialog) => root.querySelector(selector);
    const fields = (selector, root = dialog) => Array.from(root.querySelectorAll(selector));
    const call = async (command, args) => {
      if (!invoke) throw new Error("请在 Turbo 桌面应用中管理本机配置。");
      return invoke(command, args);
    };
    function problem(error) {
      const message = String(error?.message ?? error).replace(/^Error: /, "");
      const code = message.match(/os error (\d+)/i)?.[1];
      if (!code && /[㐀-鿿]/.test(message)) return esc(message);
      const note =
        /permission|access.*denied|not permitted/i.test(message) || ["1", "5", "13"].includes(code)
          ? "没有权限访问配置。请检查文件权限和系统授权后重试。"
          : /not found|no such file/i.test(message)
            ? "找不到配置位置。请检查目录后重新检测。"
            : "操作未完成。请检查配置路径和磁盘空间后重试。";
      return `<span>${note}</span><details><summary>技术详情</summary><code>${esc(message)}</code></details>`;
    }
    function dismissNotice() {
      clearTimeout(noticeTimer);
      notice.inert = true;
      notice.hidden = true;
    }
    function releaseNotice() {
      dismissNotice();
      if (notice.parentElement !== document.body) document.body.append(notice);
    }
    function scheduleDismissal() {
      clearTimeout(noticeTimer);
      if (notice.hidden || notice.dataset.error === "true" || notice.matches(":focus-within, :hover")) return;
      noticeTimer = setTimeout(dismissNotice, 4200);
    }
    notice.querySelector("button").addEventListener("click", dismissNotice);
    notice.addEventListener("mouseenter", () => clearTimeout(noticeTimer));
    notice.addEventListener("mouseleave", scheduleDismissal);
    notice.addEventListener("focusin", () => clearTimeout(noticeTimer));
    notice.addEventListener("focusout", scheduleDismissal);
    function reloadHintFor(agents) {
      const unique = new Set(agents);
      return unique.size ? reloadHint(unique.size === 1 ? [...unique][0] : null) : "";
    }
    function reloadHint(agent) {
      return agent === "codex" ? "请重新加载正在使用的 Codex 客户端。" : "请重新加载对应客户端。";
    }
    function tell(message, error = false) {
      if (!message) return dismissNotice();
      // The active modal owns the browser's top layer. A body sibling would be inert.
      const host = dialog.open ? dialog : document.body;
      if (notice.parentElement !== host) host.append(notice);
      notice.dataset.error = String(error);
      notice.toggleAttribute("data-brief", !dialog.open && !error && message.length <= 12);
      noticeMessage.setAttribute("role", error ? "alert" : "status");
      if (error) noticeMessage.innerHTML = problem(message);
      else noticeMessage.textContent = message;
      notice.inert = false;
      notice.hidden = false;
      scheduleDismissal();
    }
    function dismiss() {
      ++requestVersion;
      releaseNotice();
      dialog.close();
      dialog.replaceChildren();
      const parent = parents.pop();
      if (!parent) {
        onSubmit = undefined;
        return;
      }
      dialog.remove();
      dialog = parent.dialog;
      onSubmit = parent.submit;
      dialog.inert = false;
      dialog.removeAttribute("aria-hidden");
      parent.focus?.focus({ preventScroll: true });
    }
    function close() {
      while (dialog.open) dismiss();
    }
    function bindDialog(node) {
      node.oncancel = (event) => {
        event.preventDefault();
        if (!busy) dismiss();
      };
      node.onsubmit = (event) => {
        event.preventDefault();
        if (onSubmit) void run(() => onSubmit(event.target));
      };
    }
    bindDialog(dialog);
    function show(heading, note, body, actions, save, app, backLabel = "返回") {
      releaseNotice();
      ++requestVersion;
      if (app) {
        while (parents.length) dismiss();
      } else if (dialog.open) {
        parents.push({ dialog, submit: onSubmit, focus: document.activeElement });
        dialog.inert = true;
        dialog = document.createElement("dialog");
        dialog.className = "rt-dialog rt-secondary";
        document.body.append(dialog);
        bindDialog(dialog);
      }
      const headingId = "rt-form-heading" + (parents.length || "");
      dialog.setAttribute("aria-labelledby", headingId);
      const cancel = button("dismiss", parents.length ? backLabel : app ? "完成" : "取消");
      dialog.innerHTML = `<form><header>${app ? icon(app) : ""}<div><h2 id="${headingId}" tabindex="-1">${esc(heading)}</h2>${note ? `<p>${esc(note)}</p>` : ""}</div><button class="rt-close" type="button" data-rt="dismiss" aria-label="关闭"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="m6 6 12 12M6 18 18 6"/></svg></button></header>
        <div class="rt-body">${body}</div>
        <footer>${cancel}${actions}</footer></form>`;
      onSubmit = save;
      if (!dialog.open) dialog.showModal();
      parents.at(-1)?.dialog.setAttribute("aria-hidden", "true");
      (ui("[autofocus]") || ui("h2")).focus({ preventScroll: true });
    }
    function confirmAction(heading, note, label, action) {
      show(heading, note, "", submit(label, "danger"), action);
    }
    async function run(action) {
      if (busy) return;
      busy = true;
      const form = ui("form");
      if (form) form.setAttribute("aria-busy", "true");
      try {
        await action();
      } catch (error) {
        tell(error?.message || String(error), true);
      } finally {
        busy = false;
        form?.removeAttribute("aria-busy");
      }
    }
    async function reload(message, rescan = false) {
      const data = await call("get_routing_state", { rescan });
      state = data;
      for (const agent of availableAgents()) names[agent.id] = agent.name;
      // Count clients once, even if they own several profiles or model assignments.
      const active = state.targets.filter((target) => target.active);
      managed = visibleAgents().filter((app) => !app.error && !app.modeProblem && isManaged(app, active));
      onAgentsReady?.();
      for (const filter of fields('[data-live-agent], [data-filter="agent"]', document)) {
        const before = filter.value;
        filter.innerHTML =
          option("all", "全部智能体", before) +
          visibleAgents()
            .map((app) => option(app.id, app.name, before))
            .join("");
        agentFilter(filter);
        if (filter.value !== before) filter.dispatchEvent(new Event("change", { bubbles: true }));
      }
      document.querySelector("[data-candidate-count]").textContent = data.catalog.models.length;
      for (const key of checked) if (!find(key)) checked.delete(key);
      const apps = visibleAgents().filter(editable);
      if (filters.agent !== "unused" && !apps.some((app) => app.id === filters.agent)) filters.agent = "";
      usageIndex = list.usage(apps.map((app) => ({ app, configured: groupsFor(app).configured })));
      renderCandidates();
      renderAgents();
      renderVault(data.vaultIssue);
      renderSetup();
      const alerts = Object.entries(data.problems || {})
        .filter(
          ([key, value]) =>
            !data.agents.some((app) => app.modeProblem === value || app.error === value) &&
            !data.targets.some((target) => target.id === key && target.problem === value),
        )
        .map(([, value]) => value);
      if (!data.vaultIssue) tell(message || alerts.join(" · "), !message && alerts.length > 0);
    }
    function renderVault(issue) {
      if (!vault) return;
      vault.hidden = !issue;
      if (!issue) return;
      dismissNotice();
      setup.hidden = true;
      const [title, note, label] = issue === "migration"
        ? [
            "迁移旧版密钥",
            (state.migrationPending
              ? `还有 ${state.migrationPending} 项需要钥匙串授权，每次迁移一项。`
              : "需要钥匙串授权才能迁移旧版主密钥。") +
              "取消后可继续。迁移完成后，启动和续聊无需输入系统密码。",
            state.migrationPending ? "授权迁移一项" : "授权迁移",
          ]
        : [
            "无法验证密钥文件",
            "请检查主密钥文件的权限，或从同一份备份恢复主密钥和加密数据。Turbo 已保留原文件。",
            "重试读取",
          ];
      ui("#vault-title", vault).textContent = title;
      ui("[data-vault-message]", vault).textContent = note;
      ui("button", vault).textContent = label;
    }
    const menu = document.createElement("div");
    menu.id = "rt-agent-options";
    menu.hidden = true;
    menu.setAttribute("role", "listbox");
    document.body.append(menu);
    let opener, positionMenu;
    function hideOptions() {
      if (!opener) return;
      opener.setAttribute("aria-expanded", "false");
      opener.removeAttribute("aria-activedescendant");
      // Leave the options painted during the short exit. Never keep them interactive.
      menu.inert = true;
      menu.hidden = true;
      menu.onclick = null;
      opener = positionMenu = null;
    }
    window.addEventListener("resize", hideOptions);
    document.addEventListener("scroll", (event) => {
      if (event.target !== menu) positionMenu?.();
    }, true);
    function agentFilter(select) {
      hideOptions();
      const label = select.getAttribute("aria-label") || "筛选统计智能体";
      const trigger = select.nextElementSibling?.classList.contains("rt-agent-filter")
        ? select.nextElementSibling : document.createElement("button");
      trigger.type = "button";
      trigger.className = "rt-agent-filter";
      if (select.id) {
        trigger.id = select.id + "-picker";
        select.closest(".c-filters > div").querySelector("label").htmlFor = trigger.id;
      }
      trigger.setAttribute("role", "combobox");
      trigger.setAttribute("aria-label", label);
      trigger.setAttribute("aria-controls", menu.id);
      trigger.setAttribute("aria-expanded", "false");
      select.hidden = true;
      select.after(trigger);
      const optionContent = (entry) => {
        const app = client(entry.value);
        return (app ? icon(app) : "") + "<span>" + esc(entry.text) + "</span>";
      };
      const sync = () => {
        trigger.innerHTML = optionContent(select.selectedOptions[0]) +
          '<svg width="14" height="14" viewBox="0 0 16 16" aria-hidden="true"><path d="m4 6 4 4 4-4"/></svg>';
        trigger.dataset.selected = String(select.selectedIndex > 0);
      };
      select.onchange = () => {
        if (opener === trigger) hideOptions();
        sync();
      };
      sync();
      let current;
      const highlight = (index) => {
        current = Math.min(select.length - 1, Math.max(0, index));
        menu.querySelector("[data-current]")?.removeAttribute("data-current");
        const active = menu.children[current];
        active.dataset.current = "";
        trigger.setAttribute("aria-activedescendant", active.id);
        if (active.offsetTop < menu.scrollTop) menu.scrollTop = active.offsetTop;
        else if (active.offsetTop + active.offsetHeight > menu.scrollTop + menu.clientHeight)
          menu.scrollTop = active.offsetTop + active.offsetHeight - menu.clientHeight;
      };
      const choose = (index) => {
        hideOptions();
        select.selectedIndex = index;
        select.dispatchEvent(new Event("change", { bubbles: true }));
        trigger.focus({ preventScroll: true });
      };
      const open = () => {
        trigger.focus({ preventScroll: true });
        opener = trigger;
        trigger.setAttribute("aria-expanded", "true");
        menu.setAttribute("aria-label", label);
        menu.innerHTML = Array.from(select.options, (entry, index) =>
          `<div role="option" id="rt-agent-option-${index}" data-index="${index}" aria-selected="${entry.selected}">${optionContent(entry)}</div>`,
        ).join("");
        menu.inert = false;
        menu.hidden = false;
        positionMenu = () => {
          const rect = trigger.getBoundingClientRect();
          if (rect.bottom < 0 || rect.top > innerHeight) return hideOptions();
          const above = rect.top > innerHeight - rect.bottom && innerHeight - rect.bottom < 320;
          menu.style.maxHeight = Math.min(320, (above ? rect.top : innerHeight - rect.bottom) - 12) + "px";
          menu.style.left = Math.max(8, Math.min(rect.left, innerWidth - menu.offsetWidth - 8)) + "px";
          menu.style.top = (above ? rect.top - menu.offsetHeight - 4 : rect.bottom + 4) + "px";
        };
        positionMenu();
        menu.onmousedown = (event) => event.preventDefault();
        menu.onclick = (event) => {
          const entry = event.target.closest("[data-index]");
          if (entry) choose(Number(entry.dataset.index));
        };
        highlight(select.selectedIndex);
      };
      trigger.onblur = hideOptions;
      trigger.onclick = () => opener === trigger ? hideOptions() : open();
      trigger.onkeydown = (event) => {
        const key = event.key;
        if (!["ArrowDown", "ArrowUp", "Home", "End", "Enter", " ", "Escape"].includes(key)) return;
        if (key === "Escape" && !opener) return;
        event.preventDefault();
        event.stopPropagation();
        if (key === "Escape") return hideOptions();
        if (!opener) return open();
        if (key === "Enter" || key === " ") return choose(current);
        highlight({ ArrowDown: current + 1, ArrowUp: current - 1, Home: 0, End: select.length - 1 }[key]);
      };
    }
    function agentIcons(apps, labels, tooltip) {
      const images = apps.slice(0, 4).map((app) => icon(app, app.name)).join("");
      const extra = (max) => apps.length > max ? `<span class="rt-more-${max}">+${apps.length - max}</span>` : "";
      return `<span class="rt-used-by c-transport__detail" tabindex="0" role="img" aria-label="${tooltip === "rt-managed" ? "已接管的智能体" : "已配置的智能体"}" aria-describedby="${tooltip}">${images}${extra(4)}${extra(2)}
        <span class="c-transport__tooltip rt-usage-tooltip" role="tooltip" id="${tooltip}">${esc(labels.join("、"))}</span></span>`;
    }
    function usageIcons(item) {
      const used = usageIndex.get(item.rawModelId) || [];
      if (!used.length) return '<span class="rt-used-by"><span class="sr-only">未应用</span></span>';
      const labels = used.map(({ app, model }) => {
        const changed = model.candidateId
          ? list.differs(item, model)
          : model.apiFormat && model.apiFormat !== item.apiFormat;
        return app.name + (changed ? " · 与候选有差异" : "");
      });
      return agentIcons(used.map(({ app }) => app), labels, "rt-used-" + esc(item.candidateId));
    }
    function modelRows() {
      const rows = state.catalog.models;
      const body = ui("[data-rows]", catalog);
      const visible = list.filter(rows, usageIndex, filters);
      const scroll = body.scrollTop;
      body.innerHTML =
        visible
          .map((item, position) =>
            candidateRow({
              item,
              position,
              endpoint: list.formats[item.apiFormat] || "待设置",
              usage: usageIcons(item),
              pick: selecting
                ? `<input type="checkbox" data-pick="${esc(item.candidateId)}" aria-label="选择 ${esc(item.rawModelId)}" ${checked.has(item.candidateId) ? "checked" : ""}>`
                : "",
            }),
          )
          .join("") ||
        `<p class="b-model-catalog__message">${rows.length ? "没有匹配的候选。" + button("clear-filters", "清除筛选", "plain") : "从上游发现模型，或手动输入模型 ID。"}</p>`;
      body.scrollTop = scroll;
      const count = ui("[data-count]", catalog);
      count.textContent = selecting ? `已选 ${checked.size} 个` : visible.length === rows.length
        ? `${rows.length} 个候选` : `${visible.length} / ${rows.length} 个`;
      if (!selecting) return;
      ui('[data-rt="assign"]', catalog).disabled = !checked.size;
      ui('[data-rt="delete-picked"]', catalog).disabled = !checked.size;
      const all = ui('[data-rt="pick-all"]', catalog);
      all.textContent =
        visible.length && visible.every((row) => checked.has(row.candidateId)) ? "取消全选" : "全选";
      all.disabled = !visible.length;
    }
    function renderCandidates() {
      if (state.problems?.catalog) {
        catalog.innerHTML =
          title("模型候选", "当前清单只读。请先检查目录，修复后重新加载。", button("reload", "重新加载")) +
          `<div class="rt-error">${problem(state.problems.catalog)}</div>`;
        return;
      }
      const scroll = ui("[data-rows]", catalog)?.scrollTop || 0;
      catalog.innerHTML = `<header class="b-config-heading b-config-heading--catalog">
        <div><h2>模型候选</h2><p>${selecting ? "勾选模型后，可以批量应用或删除。" : "拖动调整优先级，编辑时选择端点。"}</p></div>
        <div class="b-catalog-review-actions">${
          selecting
            ? `<button type="button" class="b-catalog-review-open" data-rt="cancel-pick">取消</button>
              <button type="button" class="b-catalog-review-open" data-rt="assign" aria-haspopup="dialog">应用到智能体</button>
              <button type="button" class="b-catalog-review-open" data-rt="delete-picked" aria-haspopup="dialog">删除选定模型</button>`
            : `<button type="button" class="b-catalog-review-open" data-rt="start-pick" ${!state.catalog.models.length ? "disabled" : ""}>批量操作</button>`
        }
        </div></header>
        <div class="b-model-catalog__toolbar">
          <span data-count></span><input type="search" data-search placeholder="搜索模型" aria-label="搜索模型" value="${esc(filters.query)}">
          <select data-candidate-filter="endpoint" aria-label="按端点类型筛选">${formatOptions(filters.endpoint, "全部端点")}${option("unset", "待设置", filters.endpoint)}</select>
          <select data-candidate-filter="agent" aria-label="按智能体筛选">${option("", "全部智能体", filters.agent)}${visibleAgents().filter(editable).map((app) => option(app.id, app.name, filters.agent)).join("")}${option("unused", "未应用", filters.agent)}</select>
          <div class="b-model-catalog__toolbar-actions">${
            selecting
              ? '<button type="button" data-rt="pick-all">全选</button>'
              : `<button type="button" data-rt="discover" aria-haspopup="dialog"><svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="m12 12 6-6M12 7a5 5 0 1 0 5 5"/></svg>从上游发现</button>
              <button type="button" data-rt="add" aria-haspopup="dialog"><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg>添加模型</button>`
          }
          </div>
        </div>
        <div class="b-model-catalog__list" data-rows aria-live="polite"></div>`;
      bindFilterReset(ui('[data-candidate-filter="endpoint"]', catalog), "端点", "");
      bindFilterReset(ui('[data-candidate-filter="agent"]', catalog), "智能体", "");
      agentFilter(ui('[data-candidate-filter="agent"]', catalog));
      modelRows();
      ui("[data-rows]", catalog).scrollTop = scroll;
    }
    async function save(rows, message) {
      await call("save_candidates", { revision: state.catalog.revision, models: rows });
      if (dialog.open) close();
      await reload(message);
    }
    function referenceFields(app, references, replacements, single = false) {
      const groups = new Map();
      for (const ref of references || []) {
        if (!groups.has(ref.modelId)) groups.set(ref.modelId, []);
        groups.get(ref.modelId).push(ref);
      }
      return [...groups].map(([modelId, refs]) => {
        const missing = refs.find((r) => r.missing);
        const unavailable = refs.some((r) => !r.choices.length);
        const selected = refs.filter((r) => replacements[r.key]).length;
        const note = unavailable ? "没有可替代的已配置模型。请先添加其他模型。"
          : selected && selected < refs.length ? "请为其余引用选择模型，否则保留原配置。" : "";
        const controls = refs.map((ref) => {
          const title = refs.some((r) => r.scope !== ref.scope) ? ref.scope + " · " + ref.label : ref.label;
          const prompt = ref.choices.length ? (single ? "选择替代模型" : "保留原配置") : "暂无可选模型";
          return `<label><span>${esc(title)}</span>
            <select data-reference="${esc(ref.key)}" aria-label="${esc(app.name + " · " + title + " · " + modelId)}" ${unavailable ? "disabled" : ""}>
              ${option("", prompt, replacements[ref.key] || "")}
              ${ref.choices.map((id) => option(id, id, replacements[ref.key])).join("")}
            </select></label>`;
        }).join("");
        return `<div class="rt-reference">
          ${single && !missing ? "" : `<div class="rt-ref-source"><code>${esc(modelId)}</code>${missing ? `<small>${missing.label === "默认模型" ? "默认模型已不存在" : "引用的模型已不存在"}</small>` : ""}</div>`}
          ${controls}${note ? `<p>${note}</p>` : ""}</div>`;
      }).join("");
    }
    function updateReplacement(select, replacements) {
      const key = select.dataset.reference;
      if (select.value) replacements[key] = select.value;
      else delete replacements[key];
      return key;
    }
    function restoreReferenceFocus(key, content) {
      if (key) fields("[data-reference]", content).find((el) => el.dataset.reference === key)?.focus({ preventScroll: true });
    }
    function candidateRemovalRow(app, change, rows, replacements) {
      const { models, blocked, files, client: native, release, issue, references = [] } = change;
      const removable = rows.filter((row) => models.includes(row.rawModelId));
      const selected = removable.map((row) => row.rawModelId)
        .filter((id) => !references.some((ref) => ref.modelId === id)).join("、");
      const protectedModels = Object.entries(blocked)
        .filter(([name]) => !references.some((ref) => ref.modelId === name && !replacements[ref.key]))
        .map(([name, reason]) =>
        `<div class="rt-delete-protected">保留 <code>${esc(name)}</code>。${problem(reason)}</div>`,
      ).join("");
      const notes = [];
      if (app.visible === false) notes.push("已在列表中隐藏");
      if (native && (selected || !references.every((r) => r.missing)))
        notes.push(app.id === "codex" ? "从 Codex 可选列表隐藏，保留模型定义" : "包含客户端原有配置");
      if (release) notes.push("移除最后一个模型后，解除对应分配并恢复原配置");
      const details = issue
        ? `<p>这组模型无法一起安全移除。可减少勾选数量后重试，也可继续删除候选。</p>
          <details><summary>查看原因</summary><code>${esc(issue)}</code></details>`
        : files.length
        ? `<details><summary>查看 ${files.length} 个配置文件</summary>${files.map((file) => `<code>${esc(file)}</code>`).join("")}</details>`
        : "";
      return `<section class="rt-delete-agent" data-sync-source="${esc(app.id)}">
        <label>${icon(app)}<b>${esc(app.name)}</b>
          <small>保留配置</small>
          <input type="checkbox" name="syncAgent" aria-label="同步从 ${esc(app.name)} 移除" value="${esc(app.id)}" ${removable.length ? "checked" : "disabled"}>
        </label>
        <div>${selected && rows.length > 1 ? `<p>移除 <code>${esc(selected)}</code></p>` : ""}
          ${notes.length ? `<p>${esc(notes.join("。"))}。</p>` : ""}${referenceFields(app, references, replacements)}${protectedModels}${details}</div>
      </section>`;
    }
    function removeCandidates(rows, batch = false) {
      if (!rows.length || rows.some((row) => !row)) throw new Error("候选已更新，请重新选择。");
      const many = rows.length > 1;
      const summary = many ? `删除 ${rows.length} 个候选模型？` : `删除候选模型 ${rows[0].rawModelId}？`;
      const candidates = many
        ? `<details class="rt-delete-list"><summary>查看选定模型（${rows.length}）</summary>${rows.map((m) => `<code>${esc(m.rawModelId)}</code>`).join("")}</details>`
        : "";
      let preview;
      show(
        summary,
        "正在检查关联的智能体…",
        candidates + '<div data-delete-preview></div>',
        submit("确认删除", "danger"),
        async (form) => {
          if (!preview) return;
          const agents = new FormData(form).getAll("syncAgent");
          try {
            await call("apply_candidate_removal", { ticket: preview.ticket, agents });
          } catch (error) {
            // A used ticket cannot be retried. Reload the actual state, preserving the selection.
            close();
            await reload();
            throw error;
          }
          if (batch) {
            checked.clear();
            selecting = false;
          }
          close();
          const synced = agents.length ? `，已同步 ${agents.length} 个智能体。${reloadHintFor(agents)}` : "。";
          await reload(`已删除 ${rows.length} 个候选模型${synced}`);
          ui('[data-rt="start-pick"]:enabled, [data-rt="cancel-pick"], [data-search]', catalog)?.focus({ preventScroll: true });
        },
      );
      const accept = ui('[type="submit"]');
      const note = ui("header p");
      const content = ui("[data-delete-preview]");
      const replacements = Object.create(null);
      const retained = new Set();
      note.setAttribute("role", "status");
      const render = (data) => {
        const linked = availableAgents().filter((app) => Object.hasOwn(data.agents, app.id));
        if (linked.length) {
          const opened = new Set(fields("[data-sync-source]:has(details[open])", content).map((el) => el.dataset.syncSource));
          content.innerHTML = `<div class="rt-delete-heading"><b>同步从智能体移除</b>${button("toggle-sync", "取消全选", "plain")}</div>` +
            linked.map((app) => candidateRemovalRow(app, data.agents[app.id], rows, replacements)).join("");
          for (const detail of fields("details", content)) {
            if (opened.has(detail.closest("[data-sync-source]").dataset.syncSource)) detail.open = true;
          }
          const boxes = fields('[name="syncAgent"]:enabled', content);
          const toggle = ui('[data-rt="toggle-sync"]', content);
          toggle.hidden = boxes.length < 2;
          const sync = () => {
            const count = boxes.filter((box) => box.checked).length;
            let replacing = false;
            let partial = false;
            for (const box of boxes) {
              const label = ui("small", box.closest("label"));
              const change = data.agents[box.value];
              const picks = (change.references || []).filter((r) => replacements[r.key]);
              const active = picks.some((r) => change.models.includes(r.modelId));
              if (box.checked) {
                replacing ||= active;
                partial ||= picks.some((r) => !change.models.includes(r.modelId));
              }
              const repair = active && change.models.every((id) => picks.some((r) => r.modelId === id && r.missing));
              label.textContent = !box.checked ? "保留配置" : repair ? "修复引用" : `${active ? "更换并移除" : "移除"} ${change.models.length} 个`;
            }
            accept.textContent = replacing ? "更换并移除" : "确认删除";
            accept.disabled = partial;
            toggle.textContent = count === boxes.length ? "取消全选" : "全选";
            note.textContent = count
              ? `将从候选清单删除，并同步修改 ${count} 个智能体。取消勾选可保留对应配置。`
              : "仅从候选清单删除，智能体配置保持不变。";
          };
          const keepChoice = (box) => box.checked ? retained.delete(box.value) : retained.add(box.value);
          for (const box of boxes) {
            box.checked = !retained.has(box.value);
            box.onchange = () => { keepChoice(box); sync(); };
          }
          toggle.onclick = (event) => {
            event.stopPropagation();
            const all = boxes.every((box) => box.checked);
            for (const box of boxes) {
              box.checked = !all;
              keepChoice(box);
            }
            sync();
          };
          sync();
        } else {
          note.textContent = "仅从候选清单删除，之后可重新添加。";
          content.replaceChildren();
          accept.disabled = false;
        }
      };
      async function prepare(focusKey) {
        const version = ++requestVersion;
        accept.disabled = true;
        preview = null;
        content.inert = true;
        const scroll = content.parentElement.scrollTop;
        dismissNotice();
        try {
          const data = await call("preview_candidate_removal", {
            revision: state.catalog.revision,
            candidateIds: rows.map((row) => row.candidateId),
            replacements,
          });
          if (version !== requestVersion) return;
          render(data);
          preview = data;
          content.parentElement.scrollTop = scroll;
        } catch (error) {
          if (version !== requestVersion) return;
          note.textContent = "预览未完成，候选和智能体配置均已保留。";
          tell(error?.message || String(error), true);
        } finally {
          if (version === requestVersion) {
            content.inert = false;
            restoreReferenceFocus(focusKey, content);
          }
        }
      }
      content.onchange = (event) => {
        if (event.target.hasAttribute("data-reference")) void prepare(updateReplacement(event.target, replacements));
      };
      void prepare();
    }
    function editor(item, copy = false) {
      dismissNotice();
      const row = item ? list.recoverEfforts(item, usageIndex) : {};
      const id = copy ? null : row.candidateId;
      const model = item ? {
        slug: copy ? "" : row.rawModelId || "",
        displayName: row.displayName || "",
        description: row.description || "",
        contextWindow: row.contextWindow ?? null,
        apiFormat: row.apiFormat || "",
        inputModalities: row.inputModalities || [],
        supportedReasoningLevels: (row.reasoningLevels || []).map((effort) => ({ effort })),
        defaultReasoningLevel: row.reasoning || null,
      } : null;
      const revision = state.catalog.revision;
      openModelEditor(model, copy ? "copy" : id ? "edit" : "create", row.candidateId, async (draft) => {
        const next = {
          ...row,
          rawModelId: draft.slug,
          displayName: draft.displayName,
          description: draft.description,
          upstreamId: "ai-cove",
          apiFormat: draft.apiFormat,
          contextWindow: draft.contextWindow,
          reasoning: draft.defaultReasoningLevel,
          reasoningLevels: draft.supportedReasoningLevels.map((level) => level.effort),
          inputModalities: draft.inputModalities,
          source: "manual",
        };
        if (!list.same(row, next)) {
          delete next.candidateId;
          next.advertisedFormats = [];
        }
        const models = list.edit(state.catalog.models, id, next);
        await call("save_candidates", { revision, models });
        await reload(`已保存候选 ${draft.slug}`);
      });
    }

    function savedKeys() {
      return availableAgents().filter((app) => editable(app) && app.keySource === "agent");
    }
    function discovery(initial) {
      let results = [];
      if (!state.globalKey) {
        keyEditor(null, true);
        return;
      }
      show(
        "从上游发现",
        "使用全局密钥获取 AI Cove 模型。",
        `<div class="rt-toolbar rt-discovery-tools"><input type="search" placeholder="搜索模型" aria-label="筛选发现结果" data-find>${button("fetch", "获取列表")}</div>
        <p class="rt-discovery-access" hidden>${state.privateKeyFile
          ? "请检查本机密钥文件，修复后重试。旧版密钥可在配置页迁移。"
          : "点击「授权读取」后，macOS 可能会请求访问钥匙串。应用签名变化时，系统可能连续确认两次。"}</p>
        <div data-found></div>`,
        submit("加入候选") + button("reenter-key", "重新填写全局密钥", "plain") + button("authorize-discovery", state.privateKeyFile ? "重试读取" : "授权读取", "primary"),
        async (form) => {
          const ids = new Set(new FormData(form).getAll("incoming"));
          if (!ids.size) throw new Error("请勾选需要添加的模型。");
          await save(
            list.add(
              state.catalog.models,
              results.filter((m) => ids.has(m.candidateId)),
            ),
            "已加入模型候选。",
          );
        },
      );
      const fetch = ui('[data-rt="fetch"]');
      const access = ui(".rt-discovery-access");
      const toolbar = ui(".rt-discovery-tools");
      const accept = ui('[type="submit"]');
      const authorize = ui('[data-rt="authorize-discovery"]');
      const reenter = ui('[data-rt="reenter-key"]');
      ui("footer").prepend(reenter);
      const showAccess = (needed) => {
        access.hidden = authorize.hidden = reenter.hidden = !needed;
        toolbar.hidden = accept.hidden = needed;
      };
      const summary = ui("header p");
      summary.setAttribute("role", "status");
      const found = ui("[data-found]");
      const search = ui("[data-find]");
      function filterResults() {
        const term = search.value.trim().toLowerCase();
        for (const row of found.children)
          row.hidden = !row.querySelector("code").textContent.toLowerCase().includes(term);
      }
      search.oninput = filterResults;
      async function loadModels(result, interactive = false) {
        const version = ++requestVersion;
        fetch.disabled = true;
        showAccess(false);
        accept.disabled = true;
        results = [];
        found.replaceChildren();
        dismissNotice();
        summary.textContent = "正在使用全局密钥获取模型…";
        try {
          if (result?.error) throw new Error("全局密钥已保存。获取列表失败，请重试。" + result.error);
          const data = result ? result.discovery : await (interactive && !state.privateKeyFile
            ? call("discover_models", { authorize: true })
            : call("discover_models"));
          if (version !== requestVersion) return;
          results = list.sortDiscovered(data.models);
          found.innerHTML = results
            .map((m) => {
              const exists = state.catalog.models.some((row) => list.same(row, m));
              const name = `<code>${esc(m.rawModelId)}</code>`;
              if (exists) return `<div class="rt-pick rt-in-catalog" title="已在清单"><svg viewBox="0 0 20 20" role="img" aria-label="已在清单"><path d="m4 10 4 4 8-9"/></svg>${name}${list.formats[m.apiFormat] ? tag(list.formats[m.apiFormat]) : ""}</div>`;
              return `<label class="rt-pick"><input type="checkbox" name="incoming" value="${esc(m.candidateId)}">${name}${tag(list.formats[m.apiFormat] || "待选择")}</label>`;
            })
            .join("");
          filterResults();
          accept.disabled = !ui('[name="incoming"]', found);
          if (interactive) search.focus({ preventScroll: true });
          summary.textContent = `全局密钥 · 找到 ${results.length} 个模型。${data.truncated ? "上游还有下一页，未显示的模型可手动添加。" : ""}`;
        } catch (error) {
          if (version !== requestVersion) return;
          if ((error?.message || error) === "GLOBAL_KEY_ACCESS_REQUIRED") {
            summary.textContent = state.privateKeyFile
              ? "未能读取全局密钥。"
              : interactive ? "尚未获得授权，可重试或重新填写全局密钥。" : "读取已保存的全局密钥需要你的授权。";
            showAccess(true);
            authorize.focus({ preventScroll: true });
            return;
          }
          summary.textContent = "使用全局密钥获取 AI Cove 模型。";
          tell(String(error), true);
        } finally {
          if (version === requestVersion) fetch.disabled = false;
        }
      }
      fetch.onclick = (event) => {
        event.stopPropagation();
        void loadModels();
      };
      authorize.onclick = (event) => {
        event.stopPropagation();
        void loadModels(null, true);
      };
      void loadModels(initial);
    }
    function keyFields(agent, saved, setupForm = false, manualOnly = false) {
      const keys = agent || manualOnly ? [] : savedKeys();
      const picker = keys.length
        ? `<label>全局密钥来源<select name="keySource">${option("", "手动填写", "")}<optgroup label="已保存的专属密钥">${keys
            .map((app) => option(app.id, app.name + (app.keyImported ? " · 自动识别" : " · 已保存")))
            .join("")}</optgroup></select></label>`
        : "";
      return `${picker}<label>${saved ? "新密钥" : "AI Cove API 密钥"}<input ${!keys.length && !setupForm ? "autofocus" : ""} required name="apiKey" type="password" autocomplete="new-password" spellcheck="false" placeholder="粘贴 AI Cove 密钥" ${setupForm ? 'aria-describedby="setup-key-note"' : ""}></label>
        <small data-key-copy hidden>保存时会复制所选密钥。以后修改专属密钥，已保存的全局密钥保持不变。</small>`;
    }
    function bindKeySource(form) {
      const source = form.elements.keySource;
      const field = form.elements.apiKey;
      if (!source) return field;
      source.onchange = () => {
        const copy = Boolean(source.value);
        field.value = "";
        field.disabled = copy;
        field.closest("label").hidden = copy;
        ui("[data-key-copy]", form).hidden = !copy;
      };
      return source;
    }
    function renderSetup() {
      const badge = document.querySelector("[data-global-key-status]");
      badge.textContent = state.globalKey ? "全局密钥 · 已设置" : "设置全局密钥";
      if (state.vaultIssue || !state.setupRequired || !setup.hidden || dialog.open || modelEditor.open) return;
      ui("#setup-key-note", setup).textContent = keyNote();
      const installed = visibleAgents().filter(detected);
      const managed = state.agents.some((app) => connected(app.id));
      ui("[data-setup-fields]", setup).innerHTML = keyFields(null, false, true);
      const firstField = bindKeySource(ui("form", setup));
      ui('[data-rt="skip-setup"]', setup).textContent = managed ? "稍后设置" : "先用原生直连";
      const preview = ui("[data-setup-clients]", setup);
      preview.innerHTML = installed.length
        ? `<div>${installed.slice(0, 6).map((app) => icon(app, app.name)).join("")}</div><span>检测到 ${installed.length} 个智能体。保留现有连接方式。</span>`
        : "稍后可在「智能体」中选择要接入的应用。";
      setup.hidden = false;
      navigate("settings");
      firstField.focus();
    }
    async function saveSecret(form, agent, discoverAfter = false) {
      const field = form.elements.apiKey;
      const source = form.elements.keySource?.value;
      if (!discoverAfter && !agent && source) {
        field.value = "";
        await call("use_agent_key_as_global", { agent: source });
        return;
      }
      const input = { agent: source || agent, apiKey: source ? null : field.value.trim() };
      field.value = "";
      try {
        return await call(discoverAfter ? "setup_and_discover" : "set_cove_key", input);
      } finally {
        input.apiKey = "";
      }
    }
    async function completeSetup(useKey) {
      const form = ui("form", setup);
      const error = ui("[data-setup-error]", setup);
      error.hidden = true;
      form.setAttribute("aria-busy", "true");
      for (const button of fields("button", form)) button.disabled = true;
      try {
        const initial = useKey && await saveSecret(form, null, true);
        if (!useKey) {
          form.elements.apiKey.value = "";
          await call("finish_setup");
        }
        setup.hidden = true;
        navigate(useKey ? "catalog" : "settings");
        await reload(useKey ? "全局密钥已保存。选择模型后，可应用到智能体。" : "已保留现有连接方式。");
        if (useKey) discovery(initial);
      } catch (e) {
        if (setup.hidden) throw e;
        error.innerHTML = problem(e);
        error.hidden = false;
        (form.elements.apiKey.disabled ? form.elements.keySource : form.elements.apiKey).focus();
      } finally {
        form.removeAttribute("aria-busy");
        for (const button of fields("button", form)) button.disabled = false;
      }
    }
    ui("form", setup).addEventListener("submit", (event) => {
      event.preventDefault();
      void run(() => completeSetup(true));
    });
    function keyEffect(agent) {
      const affected = new Set(
        state.targets
          .filter(
            (target) =>
              target.active &&
              (agent
                ? target.selection.agent === agent
                : client(target.selection.agent)?.keySource !== "agent"),
          )
          .map((t) => names[t.selection.agent]),
      );
      return affected.size ? `更改后需重新确认 ${[...affected].join("、")} 已分配的模型。` : "";
    }
    async function reloadAfterKeyChange(agent, message, initial) {
      const before = client("codex")?.nativeVersion;
      const effect = keyEffect(agent);
      close();
      await reload();
      if (state.vaultIssue) return;
      const after = client("codex")?.nativeVersion;
      const rotated = before !== after && connected("codex");
      if (initial) discovery(initial);
      if (initial && !rotated) return;
      tell(message + effect + (rotated ? reloadHint("codex") : ""));
    }
    function keyEditor(agent, discoverAfter = false) {
      const app = agent && client(agent);
      if (app && !editable(app)) return;
      const saved = app ? app.keySource === "agent" : state.globalKey;
      const note = app
        ? app.keyImported
          ? "已从 AI Cove 配置迁入专属密钥。Turbo 接管时优先使用这把密钥。"
          : app.keyNotice || "Turbo 识别到这个智能体时优先使用它的专属密钥。"
        : "没有专属密钥或无法识别智能体时，Turbo 使用全局密钥。";
      const reset = app && state.globalKey ? "改用全局密钥" : "移除密钥";
      const reenter = discoverAfter && saved;
      const canReset = !reenter && saved;
      show(
        app ? app.name + " 专属密钥" : reenter ? "重新填写全局密钥" : "AI Cove 全局密钥",
        note + keyEffect(agent),
        `<div class="rt-fields">${keyFields(agent, saved, false, reenter)}
        <small>${keyNote()}${app && !connected(agent) ? "使用原生直连时，仍由客户端认证。" : ""}</small></div>`,
        (canReset ? button("clear-key", reset, "plain", agent) : "") +
          submit(discoverAfter ? "保存并选择模型" : "保存密钥"),
        async (form) => {
          const initial = await saveSecret(form, agent, discoverAfter);
          await reloadAfterKeyChange(agent, "密钥已保存。", discoverAfter ? initial : null);
        },
      );
      bindKeySource(ui("form")).focus();
    }
    function clearKey(agent) {
      const fallback = agent && state.globalKey;
      const label = fallback ? "改用全局密钥" : "移除密钥";
      confirmAction(
        (agent ? names[agent] : "AI Cove 全局密钥") + " · " + label,
        (fallback
          ? "移除专属密钥，后续接管使用全局密钥。"
          : agent
            ? "当前没有全局密钥。移除后，这个智能体将无法通过 Turbo 请求 AI Cove。"
            : "移除后，未识别的请求和没有专属密钥的智能体将无法通过 Turbo 请求 AI Cove。") + keyEffect(agent),
        label,
        async () => {
          await call("set_cove_key", { agent, apiKey: null });
          await reloadAfterKeyChange(agent, fallback ? "已切换到全局密钥。" : "已移除密钥。");
        },
      );
    }

    function verificationLabel(target) {
      if (!target.active) return target.problem ? "需要处理" : "等待接入";
      const { matched, total } = verification(target, recent);
      return matched ? `本次配置已验证 ${matched}/${total}` : "尚未观察到当前接入的成功请求";
    }
    function appliedLabel(model) {
      const candidate = find(model.candidateId);
      const status = !candidate ? " · 已从候选移除" : list.differs(model, candidate) ? " · 与候选有差异" : "";
      return model.rawModelId + " · " + list.formats[model.apiFormat] + status;
    }
    function detectionLabel(app) {
      if (app.error) return "检测失败";
      if (app.detected) return "已有配置";
      return app.installed ? "已安装 · 待配置" : "未检测到";
    }
    function changeMode(agent, managed) {
      const app = client(agent);
      if (!editable(app)) return;
      if (managed && !app.native?.providers.length) {
        ui("[data-model-pane=available]")?.click();
        ui("#rt-available input, #rt-available button")?.focus();
        return;
      }
      const keeping = !managed && !connected(agent);
      const manual = !managed && app.native?.providers.some((row) => row.route === "turbo");
      const action = managed ? "开启 Turbo 接管" : keeping ? "保留原配置" : "切回原生直连";
      const note = managed
        ? "将已识别的 AI Cove 地址切到本机通道，保留现有模型和默认项。"
        : keeping
          ? "下次启动和重新检测时跳过自动接管。之后可以在这里手动开启。"
          : "恢复接管前的配置，移除 Turbo 追加的模型。" +
            (manual ? "原先手动填写的 Turbo 本机地址将恢复为 AI Cove 直连地址。" : "") +
            "下次启动仍使用原生直连。";
      show(
        app.name + " · " + action,
        note,
        `<div class="rt-fields">${configPaths(app)}</div>`,
        submit(action),
        async () => {
          try {
            await call("set_agent_mode", { agent, managed });
          } catch (error) {
            if (agent !== "mcode" || !managed) throw error;
            manageAgent(agent, String(error));
            return;
          }
          close();
          await reload(
            keeping
              ? `已保留 ${app.name} 的原配置`
              : `${app.name} 已${managed ? "切换到 Turbo 接管" : "切回原生直连"}。${reloadHint(agent)}`,
          );
        },
      );
    }
    function configPaths(app) {
      return app.paths.map((path) => `<code>${esc(path)}</code>`).join("");
    }
    function configSources(app) {
      const profiles = { web: "Web", desktop: "Desktop", headless: "Headless", acp: "ACP" };
      const rows = (app.native?.providers || [])
        .map((provider) => {
          const scopes = (provider.profiles || []).map((key) => profiles[key] || key).join(" · ");
          const route = provider.route === "turbo" ? "Turbo 本机地址" : "AI Cove 地址";
          const items = provider.models
            .map((id) => {
              const format = list.formats[provider.formats?.[id]] || "由客户端决定";
              return `<div class="rt-model-detail"><code>${esc(id)}</code><small>${esc(format)}</small></div>`;
            })
            .join("");
          return `<article class="rt-provider"><header><b>${esc(provider.name)}</b><small>${esc([scopes, route].filter(Boolean).join(" · "))}</small></header>
          ${items || "<small>模型由客户端动态获取</small>"}</article>`;
        })
        .join("");
      if (!rows && !app.paths.length) return "";
      return `<details class="rt-paths"><summary>配置来源与位置</summary>${configPaths(app)}${rows}</details>`;
    }
    function connectionProblem(app, issue, groups) {
      if (!issue) return "";
      const yaml = app.id === "mcode" && /YAML|无法无损修改/.test(issue);
      const keep =
        !app.error && !connected(app.id) && !groups.assignments.length && app.native?.providers.length;
      const exportModels =
        yaml && !app.error && app.native?.providers.some((row) => row.models.length) && state.endpoint;
      const message = yaml
        ? app.error
          ? "无法读取 MiniMax 的 YAML 文件。请先在 MiniMax Code 中检查配置格式，再重新检测。"
          : `自动修改 YAML 可能影响其他设置。${exportModels ? "可导出片段手动合并，或保留原配置。" : "原文件已保留。"}`
        : problem(issue);
      const copyPath = app.paths.length ? button("copy-path", "复制配置路径", "plain", app.id) : "";
      return `<section class="rt-recovery" aria-label="配置处理方式">
        <strong>${app.error ? "配置读取失败" : "自动接管未完成"}</strong>
        <div>${message}</div>
        <div class="rt-actions">
          ${keep ? button("managed", "重试接管", "", app.id) : button("rescan-agent", "重新检测", "", app.id)}
          ${exportModels ? button("export-existing", "仅导出", "", app.id) : ""}
          ${keep ? button("direct", "保留原配置", "plain", app.id) : copyPath}
        </div>
        ${yaml ? `<details><summary>技术详情</summary><code>${esc(issue)}</code>${keep ? copyPath : ""}</details>` : ""}
      </section>`;
    }
    function exportContent(results) {
      return results
        .map(
          ({ request, value, error }) =>
            `<section class="rt-choice">${appTitle(client(request.agent))}${
              error
                ? `<div class="rt-error">${problem(error)}</div>`
                : value
                    .map(
                      (v) =>
                        `<p>${esc(v.path)}</p><pre>${esc(v.content)}</pre>${button("copy-text", "复制片段", "plain")}`,
                    )
                    .join("")
            }</section>`,
        )
        .join("");
    }
    async function exportExisting() {
      const request = { agent: "mcode", upstreamId: "ai-cove" };
      const value = await call("export_application", { request, fromClient: true });
      show(
        "导出 MiniMax 配置",
        "已保留原文件。先备份配置，把片段中的供应商合并到已有的 custom_provider 下。请在 Turbo 保存密钥，客户端可保留 YOUR_API_KEY 占位符。重新加载 MiniMax Code 后选择对应模型。",
        exportContent([{ request, value }]),
        button("close", "完成", "primary"),
      );
    }
    function manageAgents() {
      const apps = availableAgents();
      const status = (app) => detectionLabel(app) + (connected(app.id) ? " · 已接入" : "");
      const body = apps
        .map(
          (app) =>
            `<label class="rt-app-toggle">
          ${icon(app)}<span><b>${esc(app.name)}</b><small>${esc(status(app))}</small></span>
          <input type="checkbox" aria-label="显示 ${esc(app.name)}" data-visible-agent="${esc(app.id)}" ${app.visible !== false ? "checked" : ""}>
        </label>`,
        )
        .join("");
      show(
        "管理智能体",
        "勾选要使用的智能体。取消勾选会隐藏入口，已接入的配置继续生效。",
        `<div class="rt-picker-actions"><span data-visible-count></span>${button("rescan-agents", "重新检测", "plain")}${button("select-detected", "只选已检测", "plain")}${button("show-all", "全选", "plain")}</div>
        <div class="rt-app-grid">${body}</div>`,
        submit("保存选择"),
        async () => {
          const visible = Object.fromEntries(state.agents.map((app) => [app.id, app.visible !== false]));
          for (const box of boxes) visible[box.dataset.visibleAgent] = box.checked;
          await call("save_visible_agents", { visible });
          close();
          await reload("已保存智能体选择。");
        },
      );
      const boxes = fields("[data-visible-agent]");
      const sync = () => {
        const count = boxes.filter((box) => box.checked).length;
        ui("[data-visible-count]").textContent = `已选 ${count} / ${boxes.length}`;
        for (const box of boxes) box.disabled = count === 1 && box.checked;
        ui('[type="submit"]').disabled = count === 0;
      };
      for (const box of boxes) box.onchange = sync;
      const pickDetected = ui('[data-rt="select-detected"]');
      pickDetected.disabled = !apps.some(detected);
      const rescan = ui('[data-rt="rescan-agents"]');
      rescan.onclick = (event) => {
        event.stopPropagation();
        void run(async () => {
          await reload("", true);
          // Refresh the badges in place so unsaved choices and scroll position survive.
          for (const box of boxes)
            ui("small", box.closest("label")).textContent = status(client(box.dataset.visibleAgent));
          const count = availableAgents().filter(detected).length;
          pickDetected.disabled = !count;
          tell(`检测完成，找到 ${count} 个智能体。`);
          rescan.focus({ preventScroll: true });
        });
      };
      for (const control of [pickDetected, ui('[data-rt="show-all"]')]) {
        control.onclick = (event) => {
          event.stopPropagation();
          for (const box of boxes)
            box.checked = control !== pickDetected || detected(client(box.dataset.visibleAgent));
          sync();
        };
      }
      sync();
    }
    function modeSwitch(agent, managed) {
      const choice = (action, label, pressed) =>
        `<button type="button" data-rt="${action}" data-id="${esc(agent.id)}" aria-pressed="${pressed}" ${pressed || agent.error ? "disabled" : ""}>${label}</button>`;
      return `<div class="rt-mode" role="group" aria-label="${esc(agent.name)} 连接方式">${choice("managed", "Turbo 接管", managed)}${choice("direct", "原生直连", !managed)}</div>`;
    }
    function agentKey(app) {
      const label =
        app.keySource === "agent"
          ? "专属密钥"
          : connected(app.id) && app.keySource === "global"
            ? "全局密钥"
            : "设置密钥";
      const text = esc(app.name + " · " + label);
      return `<button type="button" class="rt-button plain rt-key" data-rt="key" data-id="${esc(app.id)}" aria-label="${text}" title="${text}" aria-haspopup="dialog">
        <svg viewBox="0 0 24 24" aria-hidden="true"><circle cx="8" cy="8" r="5"/><path d="m12 12 9 9m-5-5 3-3m-1 5 3-3"/></svg><span>${label}</span></button>`;
    }
    function modelSummary(app, groups) {
      if (!editable(app)) {
        if (app.error) return "已检测到客户端，配置由 Antigravity 管理";
        if (app.detected) return "已识别，配置由 Antigravity 管理";
        return app.installed ? "已检测到客户端" : "未检测到客户端";
      }
      const count = groups.configured.length;
      if (count)
        return `AI Cove · ${count} 个模型${groups.defaultModel ? "　默认 " + groups.defaultModel : ""}`;
      if (app.error) return "无法读取配置，请检查配置文件";
      if (app.native?.providers.length) return "已检测到 AI Cove 地址，模型由客户端选择";
      if (app.detected) return "已检测到配置，未发现 AI Cove 模型";
      return app.installed ? "已安装，尚未配置模型" : "未检测到客户端";
    }
    function targetRow(target) {
      const models = orderedModels(target.selection.models, state.catalog.models, target.selection)
        .map(appliedLabel)
        .join("，");
      const actions =
        (target.problem ? button("retry", "重试", "", target.id) : "") +
        (target.selection.upstreamId === "ai-cove" ? button("configure", "调整", "", target.id) : "") +
        button("release", "解除接入", "plain", target.id);
      return `<div class="rt-target"><div class="rt-name">
        <details><summary>${target.attached || target.active ? "手动分配" : "待恢复的分配"} · ${target.selection.models.length} 个模型</summary><small>${esc(models)}</small></details>
        ${target.selection.project ? `<small>${esc(target.selection.project)}</small>` : ""}
        <small data-verify="${esc(target.id)}">${esc(verificationLabel(target))}</small>
        ${target.problem ? `<div class="rt-error">${problem(target.problem)}</div>` : ""}</div>
        <div class="rt-actions">${actions}</div></div>`;
    }
    function contextHint(model) {
      return `<span class="rt-context-hint" data-model="${esc(model || "")}" hidden>
        <button type="button" aria-label="Codex 上下文提示" aria-controls="rt-context" aria-expanded="false">!</button>
        <span id="rt-context" popover="auto" role="group" aria-label="Codex 上下文设置">
          <strong></strong><span data-context-description></span>
          <span class="rt-context-actions" hidden>
            <button type="button" class="rt-button primary" data-action="use-model-windows">恢复按模型管理</button>
            <button type="button" class="rt-button" data-action="keep-global-window">保留全局设置</button>
          </span>
        </span>
      </span>`;
    }

    function bindContextHint(hint) {
      const trigger = hint.querySelector("button");
      const panel = hint.querySelector("[popover]");
      let timer;
      const show = () => {
        clearTimeout(timer);
        if (!panel.matches(":popover-open")) panel.showPopover();
        const rect = trigger.getBoundingClientRect();
        const left = Math.min(rect.right - panel.offsetWidth / 2, innerWidth - panel.offsetWidth - 12);
        panel.style.left = Math.max(12, left) + "px";
        panel.style.top = (rect.bottom + panel.offsetHeight + 16 < innerHeight
          ? rect.bottom + 6 : Math.max(8, rect.top - panel.offsetHeight - 6)) + "px";
      };
      function dismiss() {
        clearTimeout(timer);
        timer = setTimeout(() => {
          if (panel.matches(":popover-open") && !hint.matches(":hover") && !panel.matches(":focus-within")
              && !trigger.matches(":focus-visible")) panel.hidePopover();
        }, 160);
      }
      trigger.onmouseenter = trigger.onclick = show;
      trigger.onfocus = () => requestAnimationFrame(() => {
        if (document.activeElement === trigger && !hint.hidden) show();
      });
      hint.onmouseleave = hint.onfocusout = dismiss;
      panel.onmouseenter = () => clearTimeout(timer);
      panel.ontoggle = () => trigger.setAttribute("aria-expanded", String(panel.matches(":popover-open")));
    }

    function renderAgents() {
      const visible = visibleAgents();
      const group = document.querySelector("[data-managed-agents]");
      group.hidden = !managed.length;
      group.innerHTML = managed.length ? agentIcons(managed, managed.map((app) => app.name), "rt-managed") : "";
      const hiddenActive = availableAgents().filter((app) => app.visible === false && connected(app.id));
      const heading = title(
        "智能体",
        `已选 ${visible.length} / ${availableAgents().length}，本机已检测到 ${availableAgents().filter(detected).length} 个。`,
        button("manage-agents", "管理智能体"),
      );
      const rows = visible
        .map((app) => {
          const groups = groupsFor(app);
          const summary = esc(modelSummary(app, groups));
          const issue = app.modeProblem || app.error || groups.assignments.some((t) => t.problem);
          const action = issue ? "查看处理方式" : "管理";
          const status = issue
            ? app.error
              ? "读取失败"
              : app.modeProblem
                ? "接管未完成"
                : "分配需处理"
            : connected(app.id)
              ? "已接管"
              : app.native?.providers.length
                ? app.id === "codex" ? "原生直连" : "已检测到配置"
                : "";
          const tone = issue ? "warning" : connected(app.id) ? "managed" : "";
          const codex = app.id === "codex" && !issue;
          const version = app.nativeVersion || groups.assignments.find((t) => t.active)?.version || "";
          const actionStatus = codex
            ? `<span class="rt-codex-status">
                <span data-codex-status data-managed="${connected(app.id)}" data-version="${esc(version)}" class="rt-status ${tone}" data-fallback="${esc(status)}"></span>
                ${connected(app.id) && !groups.assignments.length ? contextHint(groups.defaultModel) : ""}
              </span>`
            : status ? `<span class="rt-status ${tone}">${status}</span>` : "";
          const controls = editable(app)
            ? `<div class="rt-actions">
          ${actionStatus}
          <button class="rt-button rt-manage" type="button" data-rt="manage" data-id="${esc(app.id)}" aria-label="${esc(action + " " + app.name)}" aria-haspopup="dialog">${action}<svg viewBox="0 0 16 16" aria-hidden="true"><path d="m6 4 4 4-4 4"/></svg></button>
        </div>`
            : "";
          return `<article class="rt-agent" data-client="${esc(app.id)}"><div class="rt-line">
          ${icon(app)}<div class="rt-name"><b>${esc(app.name)}</b><small title="${summary}">${summary}</small>${codex ? '<small data-codex-advice hidden></small>' : ""}</div>
          ${controls}</div></article>`;
        })
        .join("");
      agents.innerHTML =
        heading +
        rows +
        (hiddenActive.length
          ? `<p class="rt-note">${esc(hiddenActive.map((app) => app.name).join("、"))} 的接入仍保留。重新勾选后可以调整。</p>`
          : "");
      const hint = ui(".rt-context-hint", agents);
      if (hint) bindContextHint(hint);
      renderCodexStatus();
    }
    function modelSources(app, groups, modelId, forDefault = false) {
      const sources = groups.assignments
        .filter((t) => (t.active || t.attached) && t.selection.upstreamId === "ai-cove" &&
          t.selection.models.some((m) => m.rawModelId === modelId && (!forDefault ||
            !t.selection.catalogOptions?.some((o) => o.id === m.candidateId && o.visible === false))))
        .map((t) => ({ id: t.id, label: t.selection.project ? "项目 · " + t.selection.project : "Turbo 手动分配" }));
      const native = forDefault ? app.native?.defaultChoices?.includes(modelId)
        : nativeModels(app).some((m) => m.rawModelId === modelId);
      if (native) sources.push({ id: null, label: "客户端原有配置" });
      return sources;
    }
    function configuredRow(model, groups, app) {
      const id = esc(model.rawModelId);
      const primary = model.rawModelId === groups.defaultModel;
      const canSet = !model.missing && !primary && app.allowsDefault && modelSources(app, groups, model.rawModelId, true).length;
      const action = canSet
        ? `<button type="button" class="rt-button plain rt-default-model" data-rt="set-default" data-id="${id}" aria-label="将 ${id} 设为 ${esc(app.name)} 的默认模型" aria-haspopup="dialog">设为默认</button>`
        : primary && !model.missing ? tag("默认", "ready") : "";
      const status = model.missing ? "" :
        groups.additions.includes(model) && !state.problems?.catalog
          ? `<button type="button" class="rt-button plain rt-add-model" data-rt="add-configured" data-id="${id}" aria-label="将 ${id} 加入候选">加入候选</button>`
          : `<small class="rt-added">${state.problems?.catalog ? "清单只读" : "已在候选"}</small>`;
      const label = model.missing ? `修复 ${app.name} 的失效默认模型 ${model.rawModelId}` : `从 ${app.name} 移除 ${model.rawModelId}`;
      return `<li class="rt-configured" data-configured-model="${id}" ${model.missing ? "data-missing-default" : ""}>
        <div class="rt-model-id"><code>${id}</code></div>
        <small class="rt-configured-format">${model.missing ? "默认模型已不存在" : esc(list.formats[model.apiFormat] || "待确认端点")}</small>
        <div class="rt-configured-status">${status}</div>
        <div class="rt-default-action">${action}</div>
        <button type="button" class="rt-button plain ${model.missing ? "rt-repair-model" : "rt-remove-model"}" data-rt="remove-configured" data-id="${id}" aria-label="${esc(label)}" aria-haspopup="dialog">${model.missing ? "修复" : "移除"}</button></li>`;
    }
    function anchorRemoval(bubble, anchor) {
      bubble.classList.add("rt-removal-bubble");
      const position = () => {
        const rect = anchor.getBoundingClientRect();
        const gap = 10;
        const above = rect.top > innerHeight - rect.bottom;
        const room = (above ? rect.top : innerHeight - rect.bottom) - 2 * gap;
        const left = Math.max(gap, Math.min(rect.right + 8 - bubble.offsetWidth, innerWidth - bubble.offsetWidth - gap));
        bubble.dataset.placement = above ? "above" : "below";
        bubble.style.setProperty("--rt-tip", rect.left + rect.width / 2 - left + "px");
        bubble.style.setProperty("--rt-room", room + "px");
        bubble.style.left = left + "px";
        bubble.style.top = (above ? rect.top - bubble.offsetHeight - gap : rect.bottom + gap) + "px";
      };
      bubble.onclick = (event) => {
        if (event.target !== bubble || busy) return;
        const rect = bubble.getBoundingClientRect();
        if (event.clientX < rect.left || event.clientX > rect.right || event.clientY < rect.top || event.clientY > rect.bottom)
          dismiss();
      };
      const observer = new ResizeObserver(position);
      observer.observe(bubble);
      window.addEventListener("resize", position);
      window.addEventListener("scroll", position, true);
      bubble.onclose = () => {
        observer.disconnect();
        window.removeEventListener("resize", position);
        window.removeEventListener("scroll", position, true);
      };
      position();
    }
    function changeConfigured(anchor, setDefault = false) {
      const modelId = anchor.dataset.id;
      const agent = ui("[data-manager]").dataset.manager;
      const app = client(agent);
      const groups = groupsFor(app);
      const sources = modelSources(app, groups, modelId, setDefault);
      const missing = groups.configured.some((m) => m.rawModelId === modelId && m.missing);
      if (!sources.length) throw new Error("配置已变化，请重新检测后再试。");
      const selected = new Set(fields('[name="chosen"]:checked').map((box) => box.value));
      const top = ui("#rt-configured").scrollTop;
      const multiple = sources.length > 1;
      const scope = multiple
        ? `<label>来源<select name="scope" aria-label="选择要修改的配置">${sources.map((s, i) => option(String(i), s.label, "0")).join("")}</select></label>`
        : "";
      let preview;
      anchor.focus({ preventScroll: true });
      show(
        setDefault ? `设为 ${app.name} 的默认模型？` : missing ? `修复 ${app.name} 的默认模型` : `从 ${app.name} 移除 ${modelId}？`,
        "",
        `<div class="rt-removal">${scope}<div data-removal-preview role="status"></div></div>`,
        setDefault ? submit("确认设为默认") : submit(missing ? "确认修复" : "确认移除", missing ? "primary" : "danger"),
        async () => {
          if (!preview) return;
          const { ticket } = preview;
          preview = null;
          confirm.disabled = true;
          try {
            await call(setDefault ? "apply_default_model" : "apply_model_removal", { ticket });
          } catch (error) {
            feedback.innerHTML = button("preview-removal", "重新预览");
            throw error;
          }
          await reload();
          manageAgent(agent, undefined, selected);
          ui("#rt-configured").scrollTop = top;
          tell(setDefault ? `已将 ${modelId} 设为 ${app.name} 的默认模型。${reloadHint(agent)}`
            : missing ? `已修复 ${app.name} 的默认模型。${reloadHint(agent)}`
            : `已从 ${app.name} 的所选配置移除 ${modelId}。${reloadHint(agent)}`);
          ui('[role="tab"][aria-selected="true"]').focus({ preventScroll: true });
        },
        null,
        "取消",
      );
      anchorRemoval(dialog, anchor);
      const picker = ui('[name="scope"]');
      const confirm = ui('[type="submit"]');
      const feedback = ui("[data-removal-preview]");
      let replacements = Object.create(null);
      async function prepare(focusKey) {
        const source = sources[Number(picker?.value || 0)];
        const version = ++requestVersion;
        confirm.disabled = true;
        preview = null;
        tell("");
        feedback.textContent = "正在核对模型引用和配置文件…";
        try {
          const data = await call(setDefault ? "preview_default_model" : "preview_model_removal", {
            agent, modelId, targetId: source.id, ...(setDefault ? {} : { replacements }),
          });
          if (version !== requestVersion) return;
          const references = referenceFields(app, data.references, replacements, true);
          if (!setDefault && !missing) confirm.textContent = references ? "更换并移除" : "确认移除";
          if (!data.ticket) {
            feedback.innerHTML = references;
            restoreReferenceFocus(focusKey, feedback);
            return;
          }
          const note = setDefault ? `${data.previousDefault || "未指定"} → ${modelId}` : data.release
            ? "这是最后一个模型。移除后将解除分配，恢复原配置。"
            : missing ? "仅修复当前默认值，保留模型候选。"
            : !source.id && agent === "codex"
              ? "只从可选列表移除，保留目录中的模型定义。"
              : data.entries > 1
                ? `将移除 ${data.entries} 处同名配置，保留模型候选。`
                : multiple ? "只移除所选来源，其他配置仍保留。" : `只修改「${source.label}」，保留模型候选。`;
          const files = data.files.map((path) => `<code>${esc(path)}</code>`).join("");
          feedback.innerHTML = `${references}<p>${esc(note)}</p><div class="rt-removal-files">将修改<div>${files}</div></div>`;
          restoreReferenceFocus(focusKey, feedback);
          preview = data;
          confirm.disabled = false;
        } catch (error) {
          if (version !== requestVersion) return;
          feedback.innerHTML = `<div class="rt-error">${problem(error)}</div>${source.id
            ? button("configure", "调整分配", "", source.id)
            : configPaths(app) + (app.paths.length ? button("copy-path", "复制配置路径", "", agent) : "")}`;
        }
      }
      if (picker) picker.onchange = () => {
        replacements = Object.create(null);
        void prepare();
      };
      feedback.onchange = (event) => {
        if (event.target.hasAttribute("data-reference")) void prepare(updateReplacement(event.target, replacements));
      };
      feedback.onclick = (event) => {
        if (event.target.dataset.rt !== "preview-removal") return;
        event.stopPropagation();
        void prepare();
      };
      void prepare();
    }
    async function checkDesktopRestart(control) {
      control.hidden = true;
      try {
        control.hidden = (await call("codex_desktop_running")) !== true;
      } catch {
        // A failed process check must never offer to launch a desktop app.
      }
    }
    async function restartDesktop(control) {
      control.disabled = true;
      control.textContent = "正在重启…";
      try {
        await call("restart_codex");
        tell("Codex 桌面端已重启。");
      } finally {
        control.disabled = false;
        control.textContent = "重启 Codex 桌面端";
        await checkDesktopRestart(control);
      }
    }
    function manageAgent(agent, issue, selectedIds = new Set()) {
      const app = client(agent);
      if (!editable(app)) return;
      const groups = groupsFor(app);
      const managed = connected(agent);
      const { configured, available, additions, assignments } = groups;
      const problemText = issue || app.error || app.modeProblem;
      const hasModels = configured.length || assignments.length || app.native?.providers.length;
      const selectedPane = hasModels || problemText ? "configured" : "available";
      const tabs = [
        ["configured", "已配置", configured.length],
        ["available", "可选模型", available.length],
      ];
      const tabList = tabs
        .map(
          ([id, label, count]) =>
            `<button type="button" role="tab" data-model-pane="${id}" id="rt-${id}-tab" aria-controls="rt-${id}">${label}<span>${count}</span></button>`,
        )
        .join("");
      const addAll =
        additions.length > 1 && !state.problems?.catalog
          ? button("add-all-configured", `加入 ${additions.length} 个新候选`, "plain rt-add-model")
          : "";
      const empty = app.error
        ? "配置恢复后，可在这里查看已配置的模型。"
        : app.native?.providers.length
          ? "已检测到 AI Cove 地址，模型由客户端动态获取。"
          : "还没有配置 AI Cove 模型。";
      const choices = available
        .map(
          (model) => `<label class="rt-pick">
        <input type="checkbox" name="chosen" value="${esc(model.candidateId)}" ${selectedIds.has(model.candidateId) ? "checked" : ""}>
        <code>${esc(model.rawModelId)}</code><small>${esc(list.formats[model.apiFormat] || "待选择端点")}</small></label>`,
        )
        .join("");
      const hint = state.problems?.catalog
        ? "候选清单暂时不可用，请先修复。"
        : state.catalog.models.length
          ? "所有候选都已配置。"
          : "添加模型候选后，就能在这里选择。";
      const body = `<div data-manager="${esc(agent)}">
        ${connectionProblem(app, problemText, groups)}
        <div class="rt-connection"><div>${
          problemText && !managed ? "AI Cove 密钥" : `<span>连接方式</span>${modeSwitch(app, managed)}`
        }</div>${agentKey(app)}</div>
        <div class="rt-model-tabs"><div role="tablist" aria-label="${esc(app.name)} 的模型">${tabList}</div>${addAll}</div>
        <div class="rt-model-panes">
        <div id="rt-configured" role="tabpanel" aria-labelledby="rt-configured-tab" tabindex="0">
          ${agent === "codex" && managed && !assignments.length ? '<p class="rt-note" data-codex-verification></p>' : ""}
          ${assignments
            .filter((target) => target.problem)
            .map(targetRow)
            .join("")}
          ${configured.length ? `<ul class="rt-configured-list">${configured.map((model) => configuredRow(model, groups, app)).join("")}</ul>` : `<p class="rt-model-empty">${empty}</p>`}
          ${assignments
            .filter((target) => !target.problem)
            .map(targetRow)
            .join("")}${configSources(app)}
        </div>
        <div id="rt-available" role="tabpanel" aria-labelledby="rt-available-tab" tabindex="0">
          ${
            choices
              ? `<p class="rt-select-note">勾选要添加的模型，预览并确认后生效。</p>${choices}`
              : `<div class="rt-model-empty"><p>${hint}</p>${button("catalog", "前往模型候选")}</div>`
          }
        </div>
        </div>
      </div>`;
      show(
        "管理 " + app.name,
        groups.defaultModel ? esc((app.native?.missingDefault && groups.defaultModel === app.native.defaultModel ? "待修复　" : "默认模型　") + groups.defaultModel) : "",
        body,
        submit("下一步"),
        (form) => {
          if (ui("#rt-available").inert) return;
          const ids = new Set(new FormData(form).getAll("chosen"));
          if (!ids.size) return;
          assign(
            available.filter((model) => ids.has(model.candidateId)),
            agent,
          );
        },
        app,
      );
      const controls = fields("[data-model-pane]");
      const next = ui('[type="submit"]');
      const finish = ui('footer [data-rt="dismiss"]');
      if (agent === "codex") {
        renderCodexStatus();
        finish.insertAdjacentHTML("beforebegin", '<button type="button" class="rt-button plain" data-rt="restart-desktop" title="请先完成桌面端当前任务。此操作不影响 T3 或 CLI。" hidden>重启 Codex 桌面端</button>');
        void checkDesktopRestart(ui('[data-rt="restart-desktop"]'));
      }
      const sync = () => {
        const count = fields('[name="chosen"]:checked').length;
        next.disabled = !count;
        next.textContent = count ? `下一步（${count}）` : "下一步";
      };
      const selectPane = (id) => {
        const adding = id === "available";
        for (const control of controls) {
          const active = control.dataset.modelPane === id;
          control.setAttribute("aria-selected", String(active));
          control.tabIndex = active ? 0 : -1;
          ui("#" + control.getAttribute("aria-controls")).inert = !active;
        }
        const bulk = ui('[data-rt="add-all-configured"]');
        if (bulk) bulk.hidden = adding;
        finish.textContent = adding ? "取消" : "完成";
        next.hidden = !adding || !available.length;
        sync();
      };
      controls.forEach((control, index) => {
        control.onclick = () => selectPane(control.dataset.modelPane);
        control.onkeydown = (event) => {
          const nextIndex = { ArrowRight: 1 - index, ArrowLeft: 1 - index, Home: 0, End: 1 }[event.key];
          if (!Number.isInteger(nextIndex)) return;
          event.preventDefault();
          controls[nextIndex].click();
          controls[nextIndex].focus();
        };
      });
      for (const box of fields('[name="chosen"]')) box.onchange = sync;
      selectPane(selectedPane);
    }
    async function addConfigured(control) {
      const agent = ui("[data-manager]").dataset.manager;
      const groups = groupsFor(client(agent));
      const items =
        control.dataset.rt === "add-configured"
          ? groups.additions.filter((model) => model.rawModelId === control.dataset.id)
          : groups.additions;
      if (!items.length) return;
      const models = list.add(state.catalog.models, items);
      await call("save_candidates", { revision: state.catalog.revision, models });
      await reload();
      const pane = ui("#rt-configured");
      const selectedIds = new Set(fields('[name="chosen"]:checked').map((box) => box.value));
      const top = pane.scrollTop;
      manageAgent(agent, undefined, selectedIds);
      ui("#rt-configured").scrollTop = top;
      tell(`已加入 ${items.length} 个模型候选。`);
      const row = fields("[data-configured-model]").find(
        (el) => el.dataset.configuredModel === control.dataset.id,
      );
      if (row) row.tabIndex = -1;
      (row || ui('[data-model-pane="configured"]')).focus({ preventScroll: true });
    }
    function contextSource(model) {
      return model?.source === "codex-existing" ? "保留原设置" : "跟随候选";
    }
    function codexOptions(model, selection) {
      const option = selection?.catalogOptions?.find((row) => row.id === model.candidateId);
      const name = esc(model.rawModelId);
      return `<div class="rt-codex-options">
          <label><input type="checkbox" aria-label="显示 ${name}" data-visible-model ${option?.visible === false ? "" : "checked"}>显示</label>
          <label>上下文<input type="number" min="1" step="1" data-window aria-label="${name} 的 Codex 上下文" placeholder="${esc(model.contextWindow || contextSource(model))}" value="${esc(option?.window)}"></label>
          <button type="button" class="rt-button" aria-label="上移 ${name}" data-up>↑</button>
          <button type="button" class="rt-button" aria-label="下移 ${name}" data-down>↓</button>
        </div>`;
    }
    function targetForm(agent, items, current, preselect, refreshIds) {
      const defaults = (id, none = "保留原设置") =>
        option("", id ? "恢复接入前的设置" : none, id) +
        items.map((m) => option(m.candidateId, m.rawModelId, id)).join("");
      const prefs = current?.selection;
      const app = client(agent);
      const discovered = app.roles || [];
      const custom = discovered.map((role) => [role, role]);
      const aliasInputs = [...Object.entries(roles[agent] || {}), ...custom]
        .map(
          ([role, label]) =>
            `<label>${esc(label)}<select data-role="${esc(role)}">${defaults(prefs?.roles[role])}</select></label>`,
        )
        .join("");
      const dialect =
        agent === "opencode"
          ? `<label>配置格式<select name="dialect">${option("auto", "自动识别", prefs?.dialect)}${option("v1", "OpenCode V1", prefs?.dialect)}${option("v2", "OpenCode V2", prefs?.dialect)}</select></label><label class="rt-wide">项目目录（可选）<input name="project" value="${esc(prefs?.project)}" placeholder="仅写入项目模型偏好，密钥留在用户配置" ${prefs?.project ? "readonly" : ""}></label>`
          : "";
      return `<section class="rt-choice" data-agent="${agent}"><label class="rt-pick"><input type="checkbox" data-choose-agent ${preselect ? "checked" : ""}>${appTitle(app)}<small>${current ? "调整已应用版本" : esc((app.formats || []).map((f) => list.formats[f]).join(" · "))}</small></label>
        <div class="rt-grid" ${preselect ? "" : "hidden"}>
        ${
          app.allowsDefault === false
            ? `<p class="rt-wide rt-note">默认模型由 ${esc(app.name)} 管理。</p>`
            : `<label>默认模型<select name="defaultId">${defaults(prefs?.defaultId, app.requiresDefault ? "请选择默认模型" : "不指定默认项")}</select></label>`
        }${aliasInputs}${dialect}
        ${agent === "agy" ? '<p class="rt-wide rt-note">CLI 和桌面版共用网关，所选模型需使用同一种协议。</p>' : ""}
        ${agent === "dsh" ? '<p class="rt-wide rt-note">Web 和 Desktop 共用供应商。已初始化的 Headless 和 ACP 也会同步。</p>' : ""}
        ${agent === "claude-desktop" ? '<p class="rt-wide rt-note">切换到 Turbo 网关配置档案，重启 Claude Desktop 后生效。</p>' : ""}
        ${agent === "gemini" ? '<p class="rt-wide rt-note">确认应用会改用 Gemini API Key 方式，原登录会保留。</p>' : ""}
        <details class="rt-wide"><summary>${agent === "codex" ? "端点、显示顺序与上下文" : "逐模型端点与移除设置"}</summary>${items
          .map((m) => {
            const saved = prefs?.models.find((o) => o.candidateId === m.candidateId);
            const candidate = find(m.candidateId);
            const restore = saved && !refreshIds.has(m.candidateId);
            const choices = [
              saved
                ? option("saved", "保持已应用 · " + list.formats[saved.apiFormat], restore ? "saved" : "")
                : "",
              candidate
                ? option(
                    "",
                    "使用候选 · " + (list.formats[candidate.apiFormat] || "待选择"),
                    restore ? "saved" : "",
                  )
                : "",
              ...Object.entries(list.formats)
                .filter(([id]) => !app.formats || app.formats.includes(id))
                .map(([id, label]) => option(id, label)),
            ].join("");
            return `<div class="rt-override" data-model-id="${esc(m.candidateId)}"><code>${esc(m.rawModelId)}</code><select aria-label="${esc(m.rawModelId)} 的目标端点">${choices}</select>${saved ? '<label><input type="checkbox" data-remove> 移除</label>' : ""}${agent === "codex" ? codexOptions(m, prefs) : ""}</div>`;
          })
          .join("")}</details></div></section>`;
    }

    function assign(rows, agentId, binding) {
      const [base] = requestsFor(rows, state.catalog.revision, [{}]);
      const apps = visibleAgents().filter((agent) => editable(agent) && (!agentId || agent.id === agentId));
      if (!apps.length) {
        show(
          "没有可分配的智能体",
          "Antigravity 的模型由客户端管理。请先勾选其他智能体。",
          "",
          button("manage-agents", "管理智能体", "primary"),
        );
        return;
      }
      const refreshIds = new Set(binding ? [] : base.modelIds);
      const keepCodexModels =
        agentId === "codex" &&
        !binding &&
        !state.targets.some((t) => t.selection.agent === agentId) &&
        nativeModels(client(agentId)).length > 0;
      const forms = apps
        .map(({ id }) => {
          const current =
            binding ||
            state.targets.find(
              (t) =>
                t.selection.agent === id &&
                t.selection.upstreamId === base.upstreamId &&
                !t.selection.project,
            );
          const items = orderedModels(
            list.add(current?.selection.models || [], rows),
            state.catalog.models,
            current?.selection,
          );
          return targetForm(id, items, current, id === agentId, refreshIds);
        })
        .join("");
      show(
        "应用到智能体",
        keepCodexModels
          ? `保留 Codex 已配置的模型，新增 ${rows.length} 个。预览后再确认写入。`
          : `${sourceName(base.upstreamId)} · ${rows.length} 个模型。先预览，再确认写入。`,
        `<div class="rt-list">${rows.map((m) => tag(m.rawModelId)).join("")}</div>${forms}`,
        button("export", "仅导出") + submit("预览变更"),
        () => preview(false),
      );
      for (const choice of fields("[data-choose-agent]"))
        choice.onchange = () => {
          ui(".rt-grid", choice.closest("section")).hidden = !choice.checked;
        };
      for (const control of fields("[data-up],[data-down]"))
        control.onclick = () => {
          const model = control.closest("[data-model-id]");
          const up = control.hasAttribute("data-up");
          const other = up ? model.previousElementSibling : model.nextElementSibling;
          if (!other?.hasAttribute("data-model-id")) return;
          if (up) other.before(model);
          else other.after(model);
          control.focus();
        };
      function read(section) {
        const agent = section.dataset.agent;
        const roles = Object.fromEntries(
          fields("[data-role]", section).map((field) => [field.dataset.role, field.value]),
        );
        const overrides = {},
          removeIds = [],
          modelIds = [];
        for (const line of fields("[data-model-id]", section)) {
          const id = line.dataset.modelId;
          if (ui("[data-remove]", line)?.checked) removeIds.push(id);
          else {
            const value = ui("select", line).value;
            if (value === "saved") continue;
            if (find(id) && (!value || refreshIds.has(id))) modelIds.push(id);
            if (value) overrides[id] = value;
          }
        }
        return {
          ...base,
          keepCodexModels,
          catalogOptions:
            agent === "codex"
              ? fields("[data-model-id]", section)
                  .filter((el) => !removeIds.includes(el.dataset.modelId))
                  .map((el) => ({
                    id: el.dataset.modelId,
                    visible: ui("[data-visible-model]", el).checked,
                    window: Number(ui("[data-window]", el).value) || null,
                  }))
              : null,
          modelIds,
          agent,
          removeIds,
          overrides,
          roles,
          defaultId: ui('[name="defaultId"]', section)?.value || "",
          project: ui('[name="project"]', section)?.value.trim() || null,
          dialect: ui('[name="dialect"]', section)?.value || "auto",
        };
      }
      async function preview(exportOnly) {
        const specs = fields("[data-agent]")
          .filter((section) => ui("[data-choose-agent]", section).checked)
          .map(read);
        if (!specs.length) throw new Error("请选择要应用的智能体。");
        const results = [];
        for (const request of specs) {
          try {
            const value = await call(exportOnly ? "export_application" : "preview_application", { request });
            results.push({ request, value });
          } catch (error) {
            results.push({ request, error: String(error) });
          }
        }
        if (exportOnly) {
          show(
            "导出配置",
            "仅合并所需字段。使用本机地址时请在 Turbo 保存密钥，撤销时恢复原值。",
            exportContent(results),
            button("close", "完成", "primary"),
          );
          return;
        }
        showPreview(results);
      }
      ui('[data-rt="export"]').onclick = (event) => {
        event.stopPropagation();
        void run(() => preview(true));
      };
    }
    function showPreview(results) {
      const content = results
        .map(({ request, value, error }, index) => {
          const target = appTitle(client(request.agent));
          if (error)
            return `<section class="rt-choice">${target}<div class="rt-error">${problem(error)}</div></section>`;
          const defaults = value.selection.models.find(
            (m) => m.candidateId === value.selection.defaultId,
          )?.rawModelId;
          const groups = { added: "新增", updated: "更新", retained: "保留", removed: "移除" };
          const changes = Object.entries(value.changes || {})
            .filter(([, ids]) => ids.length)
            .map(([key, ids]) => tag(groups[key] + " " + ids.join("、")))
            .join("");
          const catalogOptions = (value.selection.catalogOptions ?? [])
            .map((row, i) => {
              const model = value.selection.models.find((m) => m.candidateId === row.id);
              return tag(
                `${i + 1}. ${model?.rawModelId} · ${row.visible ? "显示" : "隐藏"} · ${row.window ? Number(row.window).toLocaleString("zh-CN") : contextSource(model)}`,
              );
            })
            .join("");
          const roles = Object.entries(value.selection.roles).map(
            ([role, id]) =>
              role + " → " + value.selection.models.find((m) => m.candidateId === id)?.rawModelId,
          );
          return `<section class="rt-choice" data-preview="${index}"><label class="rt-pick"><input type="checkbox" name="apply" value="${index}" ${value.warnings.length ? "" : "checked"}>${target}${tag(value.unchanged ? "无变化" : value.warnings.length ? "需确认" : "待应用")}</label>
          <div class="rt-list">${changes}${catalogOptions}</div>
          <p>默认模型　${esc(defaults || "保留原设置")}　${esc(roles.join(" · "))}</p>
          ${value.routes.map((route) => `<div class="rt-route"><b>${esc(route.model)}</b><small>${esc(list.formats[route.apiFormat] || "")} · ${esc(route.transport || "HTTP")}</small><code>${esc(route.url)}</code></div>`).join("")}
          ${value.files.map((file) => `<details><summary>${esc(file.path)}</summary><code>${esc(file.fields.join(" · "))}</code></details>`).join("")}
          ${value.warnings.map((w) => `<p class="rt-error">${esc(w)}</p>`).join("")}<div role="status" data-outcome></div></section>`;
        })
        .join("");
      show(
        "确认配置变更",
        "勾选要由 Turbo 接管的智能体。确认后请重新加载对应客户端。",
        content,
        results.some((r) => r.value) ? submit("确认应用") : "",
        async (form) => {
          const chosen = new FormData(form).getAll("apply");
          if (!chosen.length) throw new Error("没有选中可以应用的目标。");
          let count = 0;
          const changed = [];
          for (const i of chosen) {
            const section = ui(`[data-preview="${i}"]`);
            const row = results[i];
            const box = ui("input", section);
            const outcome = ui("[data-outcome]", section);
            box.disabled = true;
            try {
              await call("apply_application", { ticket: row.value.ticket });
              if (!row.value.unchanged) changed.push(row.value.selection.agent);
              outcome.textContent = "已写入，等待请求验证。";
              count++;
            } catch (error) {
              outcome.className = "rt-error";
              outcome.innerHTML = problem(error);
              const retry = document.createElement("button");
              retry.className = "rt-button";
              retry.type = "button";
              retry.textContent = "重新预览此项";
              retry.onclick = () =>
                run(async () => {
                  const request = { ...row.request, revision: state.catalog.revision };
                  const value = await call("preview_application", { request });
                  dismiss();
                  showPreview([{ request, value }]);
                });
              section.append(retry);
            }
          }
          if (count === chosen.length) {
            checked.clear();
            selecting = false;
            close();
            navigate("agents");
          }
          await reload(
            `已应用 ${count} 个目标。` +
              reloadHintFor(changed) +
              (count === chosen.length ? "" : "未成功的目标可单独重试。"),
          );
        },
        null,
        "返回调整",
      );
    }
    async function act(control) {
      const { rt: action, id } = control.dataset;
      // A pointer click in WebKit can leave focus on the previous input. Nested
      // dialogs need the actual trigger when returning to the parent form.
      if (dialog.open && dialog.contains(control)) control.focus({ preventScroll: true });
      if (!state) await reload();
      const item = find(id);
      const target = state.targets.find((t) => t.id === id);
      switch (action) {
        case "unlock-vault":
          control.disabled = true;
          control.setAttribute("aria-busy", "true");
          try {
            await call("unlock_routing_vault");
            await reload(state.vaultIssue === "migration" ? "密钥迁移完成。" : "已重新读取密钥。");
          } catch (error) {
            await reload();
            throw error;
          } finally {
            control.disabled = false;
            control.removeAttribute("aria-busy");
          }
          break;
        case "dismiss":
          dismiss();
          break;
        case "close":
          close();
          break;
        case "restart-desktop":
          await restartDesktop(control);
          break;
        case "manage":
          manageAgent(id);
          break;
        case "remove-configured":
        case "set-default":
          changeConfigured(control, action === "set-default");
          break;
        case "add-configured":
        case "add-all-configured":
          await addConfigured(control);
          break;
        case "rescan-agent":
          await reload("", true);
          manageAgent(id);
          break;
        case "export-existing":
          await exportExisting();
          break;
        case "catalog":
          close();
          navigate("catalog");
          break;
        case "manage-agents":
          manageAgents();
          break;
        case "reload":
          await reload("", true);
          break;
        case "add":
          editor();
          break;
        case "edit":
          editor(item);
          break;
        case "copy":
          editor(item, true);
          break;
        case "copy-path":
        case "copy-text":
          try {
            const content =
              action === "copy-path"
                ? client(id).paths.join("\n")
                : control.previousElementSibling.textContent;
            await navigator.clipboard.writeText(content);
            control.textContent = "已复制";
          } catch {
            tell(
              action === "copy-path"
                ? "无法访问剪贴板。展开配置来源与位置，可手动复制路径。"
                : "无法访问剪贴板，请选中上方的配置片段并手动复制。",
              true,
            );
          }
          break;
        case "remove":
          removeCandidates([item]);
          break;
        case "delete-picked":
          removeCandidates(selected(), true);
          break;
        case "clear-filters":
          Object.assign(filters, { query: "", endpoint: "", agent: "" });
          renderCandidates();
          ui("[data-search]", catalog).focus();
          break;
        case "start-pick":
        case "cancel-pick":
          checked.clear();
          selecting = action === "start-pick";
          renderCandidates();
          ui(selecting ? "[data-pick]" : '[data-rt="start-pick"]', catalog)?.focus({ preventScroll: true });
          break;
        case "pick-all": {
          const boxes = fields("[data-pick]", catalog);
          const clear = boxes.every((b) => b.checked);
          for (const box of boxes)
            if (clear) checked.delete(box.dataset.pick);
            else checked.add(box.dataset.pick);
          modelRows();
          break;
        }
        case "assign":
          assign(selected());
          break;
        case "configure":
          assign(
            orderedModels(target.selection.models, state.catalog.models, target.selection).map(
              (m) => find(m.candidateId) || m,
            ),
            target.selection.agent,
            target,
          );
          break;
        case "release":
          confirmAction(
            `解除 ${names[target.selection.agent]} 接入`,
            "恢复由 Turbo 写入且未被外部修改的字段。其他智能体和候选清单保持不变。",
            "解除接入",
            async () => {
              await call("release_target", { id });
              close();
              await reload("已解除接入。" + reloadHint(target.selection.agent));
            },
          );
          break;
        case "retry":
          await call("retry_target", { id });
          close();
          await reload("已重试。" + reloadHint(target.selection.agent));
          break;
        case "key":
          keyEditor(id || null);
          break;
        case "reenter-key":
          keyEditor(null, true);
          break;
        case "clear-key":
          clearKey(id || null);
          break;
        case "skip-setup":
          await completeSetup(false);
          break;
        case "direct":
        case "managed":
          changeMode(id, action === "managed");
          break;
        case "discover":
          discovery();
          break;
      }
    }
    document.addEventListener("click", (event) => {
      const action = event.target.closest("[data-rt]");
      if (action) void run(() => act(action));
    });
    catalog.addEventListener("input", (event) => {
      if (event.target.hasAttribute("data-search")) {
        filters.query = event.target.value;
        ui("[data-rows]", catalog).scrollTop = 0;
        modelRows();
      }
    });
    catalog.addEventListener("change", (event) => {
      const field = event.target;
      const { pick, candidateFilter } = field.dataset;
      if (candidateFilter) {
        filters[candidateFilter] = field.value;
        ui("[data-rows]", catalog).scrollTop = 0;
        modelRows();
        return;
      }
      if (!pick) return;
      if (field.checked) checked.add(pick);
      else checked.delete(pick);
      modelRows();
      ui(`[data-pick="${pick}"]`, catalog)?.focus({ preventScroll: true });
    });
    function reorder(id, before) {
      if (selecting || !before || id === before) return;
      void run(async () => {
        await save(list.move(state.catalog.models, id, before), "候选顺序已保存。");
        ui(`[data-move="${id}"]`, catalog)?.focus();
      });
    }
    catalog.addEventListener("keydown", (event) => {
      const { move, index } = event.target.dataset;
      if (!move || !["ArrowUp", "ArrowDown"].includes(event.key)) return;
      event.preventDefault();
      const handles = fields("[data-move]", catalog);
      reorder(move, handles[Number(index) + (event.key === "ArrowUp" ? -1 : 1)]?.dataset.move);
    });
    return {
      reorder,
      notify: tell,
      reloadHint,
      sourceName,
      managedAgentCount: () => managed?.length,
      managedModels: () => managedModels(state),
      matchedOperation,
      requestIcon(id) {
        const app = state && client(id);
        return app && released(app) ? icon(app, app.name) : "";
      },
      refreshTransport() {
        if (state && activeView === "catalog" && !state.problems?.catalog) modelRows();
      },
      canMaintainCodex: () =>
        Boolean(
          state &&
            client("codex")?.visible !== false &&
            connected("codex") &&
            !state.targets.some((t) => t.selection.agent === "codex"),
        ),
      activate(view) {
        if (view === activeView && state) return;
        activeView = view;
        if (
          (!state || ["agents", "settings", "catalog"].includes(view)) &&
          !busy &&
          !dialog.open &&
          !modelEditor.open
        )
          void run(() => reload());
      },
      observe(events, ready, vaultIssue) {
        if (state && !busy && vaultIssue !== undefined && state.vaultIssue !== vaultIssue) {
          state.vaultIssue = vaultIssue;
          renderVault(vaultIssue);
        }
        if (ready && state && !state.endpoint && !dialog.open && !busy) void run(() => reload());
        recent = events || [];
        if (state)
          for (const target of state.targets) {
            const node = fields("[data-verify]").find((n) => n.dataset.verify === target.id);
            if (node) node.textContent = verificationLabel(target);
          }
      },
    };
  }
  window.TurboAgents = { bind, names };
})();
