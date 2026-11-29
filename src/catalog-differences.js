(() => {
  "use strict";
  const names = {
    display_name: "显示名称",
    description: "模型描述",
    visibility: "在 Codex 中显示",
    context_window: "上下文窗口",
    max_context_window: "最大上下文",
    auto_compact_token_limit: "自动压缩阈值",
    effective_context_window_percent: "可用上下文比例",
    default_reasoning_level: "默认推理强度",
    supported_reasoning_levels: "可选推理强度",
    base_instructions: "基础指令",
    model_messages: "模型消息模板",
    input_modalities: "输入类型",
    shell_type: "Shell 工具类型",
    tool_mode: "工具模式",
    supports_search_tool: "搜索工具",
    supports_parallel_tool_calls: "并行工具调用",
    supports_image_detail_original: "原始图片细节",
    experimental_supported_tools: "实验工具",
    service_tiers: "服务档位",
    default_service_tier: "默认服务档位",
    use_responses_lite: "精简 Responses 模式",
    minimal_client_version: "最低客户端版本",
    prefer_websockets: "优先使用 WebSocket",
    additional_speed_tiers: "附加速度档位",
    apply_patch_tool_type: "补丁工具类型",
    availability_nux: "可用性提示",
    supports_reasoning_summary_parameter: "推理摘要参数",
    upgrade: "升级提示",
    default_reasoning_summary: "默认推理摘要",
    default_verbosity: "默认详细程度",
    truncation_policy: "截断策略",
    support_verbosity: "详细程度设置",
    supported_in_api: "API 可用性",
  };
  const fieldOrder = new Map(Object.keys(names).map((key, index) => [key, index]));
  const node = (tag, text, cls) => {
    const el = document.createElement(tag);
    if (text != null) el.textContent = text;
    if (cls) el.className = cls;
    return el;
  };
  function valueText(value, field) {
    if (value === undefined) return "未声明";
    if (value === null) return "空值（null）";
    if (field === "visibility" && typeof value === "string")
      return { list: "显示（list）", hide: "隐藏（hide）", none: "不列出（none）" }[value] || value;
    if (typeof value === "string") return value || "空字符串";
    if (typeof value === "boolean") return value ? "是（true）" : "否（false）";
    if (typeof value === "number")
      return Number.isSafeInteger(value) ? value.toLocaleString("zh-CN") : String(value);
    return JSON.stringify(value, null, 2);
  }
  function previewValue(text, at) {
    if (text.length <= 96 && !text.includes("\n")) return node("span", text, "b-diff-value");
    const start = Math.max(0, Math.min(text.length - 76, at - 24));
    const excerpt =
      (start ? "…" : "") + text.slice(start, start + 100) + (text.length > start + 100 ? "…" : "");
    const box = node("div", null, "b-diff-value");
    box.append(node("span", excerpt));
    const full = node("details");
    full.append(node("summary", "查看完整值"));
    full.addEventListener("toggle", () => {
      if (full.open && !full.querySelector("pre")) full.append(node("pre", text));
    });
    box.append(full);
    return box;
  }
  function bind({ dialog, invoke, getModels, hasDraft, onSaved }) {
    if (!dialog) return;
    const part = (name) => dialog.querySelector("[data-review-" + name + "]");
    const list = part("list"),
      filter = part("filter"),
      summary = part("summary"),
      selection = part("selection"),
      notice = part("notice"),
      save = part("save"),
      close = part("close"),
      reload = part("reload"),
      removal = part("removal"),
      confirmRemoval = part("confirm");
    let generation = 0,
      snapshot,
      saving = false,
      opener,
      order = [],
      radioId = 0;
    const picks = new Map();
    const errorDetails = part("error");
    function report(error, fallback) {
      // Tauri returns a typed user message. Platform errors stay behind an explicit disclosure.
      notice.textContent = typeof error?.detail === "string" ? error.message : fallback;
      const detail = error?.detail || String(error?.message || error);
      errorDetails.hidden = detail === notice.textContent;
      errorDetails.querySelector("pre").textContent = detail;
    }
    function footer() {
      const removed = [...picks.values()].filter((d) => d.removes);
      selection.textContent = picks.size ? "已选择 " + picks.size + " 项" : "未选择项目";
      removal.hidden = removed.length === 0;
      removal.querySelector("span").textContent = removed.length
        ? "确认从本地移除：" + removed.map((d) => d.slug).join("、")
        : "";
      save.disabled = saving || hasDraft() || !picks.size || (!!removed.length && !confirmRemoval.checked);
    }
    function fieldRow(slug, d) {
      const item = node("fieldset", null, "b-diff-field");
      const legend = node(
        "legend",
        d.field === null ? "模型条目" : Object.hasOwn(names, d.field) ? names[d.field] : d.field,
      );
      if (d.kept) legend.append(node("small", "已保留本地"));
      item.append(legend);
      const sides = node("div", null, "b-diff-sides");
      let local = valueText(d.local, d.field),
        codex = valueText(d.codex, d.field);
      if (local === codex && typeof d.local !== typeof d.codex) {
        if (typeof d.local === "string") local = JSON.stringify(d.local);
        if (typeof d.codex === "string") codex = JSON.stringify(d.codex);
      }
      let at = 0;
      while (at < Math.min(local.length, codex.length) && local[at] === codex[at]) at++;
      const name = "catalog-difference-" + ++radioId;
      for (const side of ["local", "codex"]) {
        const cell = node("div", null, "b-diff-side"),
          label = node("label"),
          input = node("input");
        input.type = "radio";
        input.name = name;
        input.value = side;
        input.checked = picks.get(d)?.choice === side;
        input.disabled = hasDraft() || (side === "codex" && !snapshot.rootAvailable);
        const removes = side === "codex" && d.field === null && d.codex === undefined;
        const action =
          side === "local"
            ? "保留本地"
            : removes
              ? "采用默认：移除此模型"
              : d.field === null
                ? "采用默认：添加此模型"
                : "采用 Codex 默认";
        label.append(input, document.createTextNode(action));
        cell.append(label);
        cell.append(
          d.field === null && d[side] === undefined
            ? node("span", "没有此模型", "b-diff-value")
            : previewValue(side === "local" ? local : codex, at),
        );
        input.addEventListener("change", () => {
          picks.set(d, { slug, field: d.field, choice: side, removes });
          confirmRemoval.checked = false;
          footer();
        });
        sides.append(cell);
      }
      item.append(sides);
      return item;
    }
    function renderGroups() {
      const slugs = filter.value ? order.filter((s) => s === filter.value) : order;
      const count = slugs.reduce((n, s) => n + snapshot.models[s].length, 0);
      summary.textContent = slugs.length + " 个模型 · " + count + " 项差异";
      list.replaceChildren();
      list.scrollTop = 0;
      if (!slugs.length) {
        list.append(node("p", "两份目录一致，没有需要处理的差异。", "b-diff-empty"));
        return;
      }
      for (const [i, slug] of slugs.entries()) {
        const group = node("details", null, "b-diff-model"),
          title = node("summary"),
          fields = [...snapshot.models[slug]].sort(
            (a, b) => (fieldOrder.get(a.field) ?? Infinity) - (fieldOrder.get(b.field) ?? Infinity),
          );
        title.append(node("strong", slug), node("span", fields.length + " 项"));
        group.append(title);
        const populate = () => {
          if (group.open && group.children.length === 1)
            group.append(...fields.map((d) => fieldRow(slug, d)));
        };
        group.open = i === 0;
        populate();
        group.addEventListener("toggle", populate);
        list.append(group);
      }
    }
    async function load(wanted) {
      const id = ++generation;
      snapshot = null;
      picks.clear();
      confirmRemoval.checked = false;
      footer();
      filter.replaceChildren();
      filter.disabled = true;
      reload.hidden = true;
      list.replaceChildren();
      notice.textContent = "";
      errorDetails.hidden = true;
      errorDetails.open = false;
      summary.textContent = "正在读取差异…";
      try {
        if (!invoke) throw new Error("请在 Turbo 桌面客户端中查看本地模型目录。");
        const next = await invoke("get_catalog_differences");
        if (id !== generation || !dialog.open) return;
        snapshot = next;
        const sorted = new Set([...getModels().map((m) => m.slug), ...Object.keys(next.models)]);
        order = [...sorted].filter((s) => Object.hasOwn(next.models, s));
        const opt = (value, text) => {
          const el = node("option", text);
          el.value = value;
          return el;
        };
        filter.append(opt("", "全部模型"), ...order.map((s) => opt(s, s)));
        filter.value = order.includes(wanted) ? wanted : "";
        filter.disabled = !order.length;
        if (hasDraft())
          notice.textContent = "模型候选有未保存的修改。请先关闭清单，保存或撤销列表或编辑器中的修改。";
        else if (!next.rootAvailable)
          notice.textContent = "Codex 内置目录暂时不可用。这里展示上次读取的值，目前只能保留本地。";
        renderGroups();
      } catch (error) {
        if (id !== generation || !dialog.open) return;
        summary.textContent = "未能读取差异";
        report(
          error,
          invoke ? "无法读取本地目录，请检查 Codex 后重新读取。" : "请在 Turbo 桌面客户端查看本地模型目录。",
        );
        reload.textContent = "重新读取";
        reload.hidden = false;
      }
    }
    document.addEventListener("click", (event) => {
      const trigger = event.target.closest?.("[data-model-differences]");
      if (!trigger || dialog.open) return;
      opener = trigger;
      dialog.showModal();
      void load(trigger.dataset.modelDifferences);
    });
    filter.addEventListener("change", renderGroups);
    confirmRemoval.addEventListener("change", footer);
    close.addEventListener("click", () => dialog.close());
    reload.addEventListener("click", () => load(filter.value));
    dialog.addEventListener("cancel", (e) => {
      if (saving) e.preventDefault();
    });
    dialog.addEventListener("close", () => {
      generation++;
      snapshot = null;
      picks.clear();
      list.replaceChildren();
      (opener?.isConnected ? opener : document.querySelector(".b-catalog-review-open"))?.focus();
    });
    save.addEventListener("click", async () => {
      if (save.disabled || !snapshot) return;
      const decisions = [...picks.values()].map(({ slug, field, choice }) => ({ slug, field, choice }));
      saving = true;
      close.disabled = true;
      filter.disabled = true;
      list.inert = true;
      reload.hidden = true;
      confirmRemoval.disabled = true;
      footer();
      try {
        const catalog = await invoke("resolve_catalog_differences", {
          revision: snapshot.revision,
          decisions,
        });
        onSaved(catalog, decisions.length);
        dialog.close();
      } catch (error) {
        report(error, "未能确认保存结果。请重新读取，再查看所选字段。");
        reload.textContent = "重新读取并清除选择";
        reload.hidden = false;
      } finally {
        saving = false;
        close.disabled = false;
        filter.disabled = false;
        list.inert = false;
        confirmRemoval.disabled = false;
        footer();
      }
    });
  }
  window.TurboCatalogDifferences = { bind };
})();
