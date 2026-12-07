"use strict";

const byId = (id) => document.getElementById(id);
const setText = (id, value) => { byId(id).textContent = value; };
const tether = window.tether;
const statusNames = {
  idle: "空闲", running: "运行中", completed: "已完成", failed: "失败", cancelled: "已取消",
};
const themeNames = { light: "浅色", dark: "深色" };
const topicInputs = [...byId("topics").querySelectorAll("input")];
const rpcButtons = [...document.querySelectorAll("[data-rpc]")];
const badgeButtons = ["badge-set", "badge-increment", "badge-clear"].map(byId);
const eventLog = byId("event-log");
const clock = new Intl.DateTimeFormat("zh-CN", {
  hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false,
});
let badgeCount = 0;
let activeTopics = topicInputs.filter((input) => input.checked).map((input) => input.value);

function feedback(id, message, tone = "") {
  const element = byId(id);
  element.textContent = message;
  element.dataset.tone = tone;
}

function errorText(error) {
  return error.code ? `${error.code} · ${error.message}` : error.message;
}

function setTheme(theme) {
  if (theme !== "light" && theme !== "dark") return;
  document.documentElement.classList.toggle("light", theme === "light");
  document.documentElement.classList.toggle("dark", theme === "dark");
  setText("theme", themeNames[theme]);
}

function showApp(app) {
  setTheme(app.theme);
  setText("active-view", app.active_view ?? "无");
  setText("active-workspace", app.active_workspace_id ?? "无");
  setText("active-session", app.active_session_id ?? "无");
}

function showSettings(settings) {
  setText("greeting", settings.greeting || "未设置欢迎语");
}

function showCounts({ workspaces, sessions, runners }) {
  setText("workspace-count", workspaces.length);
  setText("session-count", sessions.length);
  if (runners) setText("runner-count", runners.length);
}

function showSessions(sessions) {
  const recent = [...sessions].sort((a, b) => b.updated_at_ms - a.updated_at_ms).slice(0, 8);
  const rows = recent.map((session) => {
    const row = document.createElement("tr");
    for (const value of [
      session.title || "未命名会话",
      session.runner_id,
      statusNames[session.status] ?? session.status,
    ]) {
      row.insertCell().textContent = value;
    }
    return row;
  });
  byId("session-rows").replaceChildren(...rows);
  byId("sessions").hidden = rows.length === 0;
  return rows.length;
}

function appendEvent(event, summary) {
  const entry = document.createElement("li");
  const time = document.createElement("time");
  const name = document.createElement("code");
  const detail = document.createElement("span");
  const now = new Date();
  time.dateTime = now.toISOString();
  time.textContent = clock.format(now);
  name.textContent = event;
  detail.textContent = summary;
  entry.append(time, name, detail);
  eventLog.prepend(entry);
  if (eventLog.childElementCount > 80) eventLog.lastElementChild.remove();
  byId("events-empty").hidden = true;
  byId("clear-events").disabled = false;
}

function bindAction(id, output, action, group = [byId(id)]) {
  byId(id).addEventListener("click", async () => {
    group.forEach((button) => { button.disabled = true; });
    feedback(output, "处理中…");
    try {
      feedback(output, await action(), "success");
    } catch (error) {
      feedback(output, errorText(error), "error");
    } finally {
      group.forEach((button) => { button.disabled = false; });
    }
  });
}

function loadCore() {
  return Promise.all([tether.invoke("core.list_workspaces"), tether.invoke("core.list_sessions")]);
}

function expectRejection(request, code, label) {
  return request.then(
    () => { throw new Error(`${label}意外成功，预期收到 ${code}`); },
    (error) => {
      if (error.code !== code) throw error;
      return `自检通过 · ${errorText(error)}`;
    },
  );
}

bindAction("refresh", "snapshot-feedback", async () => {
  const [[workspaces, sessions], runners, app] = await Promise.all([
    loadCore(), tether.invoke("core.list_runners"), tether.invoke("app.get_state"),
  ]);
  showCounts({ workspaces, sessions, runners });
  showApp(app);
  return "快照已刷新。";
});

bindAction("query", "query-feedback", async () => {
  const [workspaces, sessions] = await loadCore();
  showCounts({ workspaces, sessions });
  const shown = showSessions(sessions);
  return shown
    ? `${workspaces.length} 个工作区，展示最近 ${shown} 个会话。`
    : `${workspaces.length} 个工作区，暂无会话。`;
});

bindAction("toast", "action-feedback", async () => {
  await tether.invoke("app.toast", { message: "来自 WebView 示例的提示", tone: "info" });
  return "提示已发送。";
});

bindAction("copy", "action-feedback", async () => {
  const fields = {
    "插件 ID": "plugin-id", "宿主版本": "host-version", "主题": "theme",
    "工作区": "workspace-count", "会话": "session-count", "执行器": "runner-count",
  };
  const text = Object.entries(fields).map(([label, id]) => `${label} · ${byId(id).textContent}`).join("\n");
  await tether.invoke("app.copy_text", { text }).catch((error) => {
    if (error.code !== "not_found") throw error;
    return tether.invoke("app.clipboard_write", { text });
  });
  return "状态摘要已复制。";
});

bindAction("get-state", "action-feedback", async () => {
  showApp(await tether.invoke("app.get_state"));
  byId("host-state").hidden = false;
  return "宿主状态已更新。";
});

for (const [id, nextCount] of [
  ["badge-set", () => 1],
  ["badge-increment", () => badgeCount + 1],
  ["badge-clear", () => 0],
]) {
  bindAction(id, "action-feedback", async () => {
    const count = nextCount();
    await tether.invoke("ui.set_badge", { target: "rail", count, dot: false });
    badgeCount = count;
    setText("badge-count", count);
    return count ? `侧栏角标已设为 ${count}。` : "侧栏角标已清除。";
  }, badgeButtons);
}

byId("topics").addEventListener("change", async () => {
  const topics = topicInputs.filter((input) => input.checked).map((input) => input.value);
  byId("topics").disabled = true;
  feedback("topics-feedback", "正在更新订阅…");
  try {
    ({ topics: activeTopics } = await tether.subscribe(topics));
    feedback("topics-feedback", activeTopics.length ? "订阅已更新。" : "主题订阅已暂停。", "success");
  } catch (error) {
    feedback("topics-feedback", errorText(error), "error");
  } finally {
    topicInputs.forEach((input) => { input.checked = activeTopics.includes(input.value); });
    byId("topics").disabled = false;
  }
});

byId("clear-events").addEventListener("click", () => {
  eventLog.replaceChildren();
  byId("events-empty").hidden = false;
  byId("clear-events").disabled = true;
});

bindAction("check-rpc", "check-feedback", () => expectRejection(
  tether.invoke("ui.render", { slot: "main_view", root: { kind: "text", value: "blocked" } }),
  "forbidden",
  "主视图声明式渲染",
));
bindAction("check-message", "check-feedback", () => expectRejection(
  tether.postMessage({ ping: true }), "unavailable", "子进程消息",
));

window.addEventListener("themechange", (event) => setTheme(event.detail.theme));

async function initialize() {
  if (!tether) {
    feedback("connection", "请在 Tether 中打开此插件。", "error");
    return;
  }

  const events = {
    "app.changed": ({ app }) => {
      showApp(app);
      return `${themeNames[app.theme]} · ${app.active_view ?? "无活动视图"}`;
    },
    "settings.updated": ({ settings }) => {
      showSettings(settings);
      return `欢迎语 · ${byId("greeting").textContent}`;
    },
    "core.session_updated": ({ session }) =>
      `${session.title || "未命名会话"} · ${statusNames[session.status] ?? session.status}`,
    "core.session_deleted": ({ session_id }) => `已删除会话 ${session_id}`,
    "core.workspace_changed": ({ workspaces }) => {
      setText("workspace-count", workspaces.length);
      return `${workspaces.length} 个工作区`;
    },
    "core.usage_updated": ({ session_id, usage }) =>
      `会话 ${session_id} · ${usage.total_tokens ?? "未报告"} 个 Token`,
    "core.account_updated": ({ account }) => `${account.runner_id} 的账号额度已更新`,
  };
  for (const [event, summarize] of Object.entries(events)) {
    tether.on(event, (params) => appendEvent(event, summarize(params)));
  }

  try {
    const init = await tether.ready();
    setText("plugin-id", init.plugin_id);
    setText("host-version", init.host_version);
    showApp(init.app);
    showSettings(init.settings);
    showCounts(init.snapshot);
    rpcButtons.forEach((button) => { button.disabled = false; });
    byId("topics").disabled = false;
    feedback("connection", "已连接宿主", "success");
  } catch (error) {
    feedback("connection", errorText(error), "error");
  }
}

initialize();
