// switchboard lifecycle reporting for OpenCode v2. Add this directory to
// "plugins" in ~/.config/opencode/cli.json.
// It is a TUI plugin, so `switchboard-hook` runs under the TUI process, not the
// background server. Each event runs `switchboard-hook opencode <event>`.

import { spawn } from "node:child_process";
import os from "node:os";
import path from "node:path";

const hook =
  process.env.SWITCHBOARD_HOOK || path.join(os.homedir(), ".local/bin/switchboard-hook");
const POLL_MS = 250;

function send(event, sessionID, extra = {}) {
  if (typeof sessionID !== "string" || !sessionID) return;
  try {
    const payload = { cwd: process.cwd(), session_id: sessionID, ...extra };
    const child = spawn(hook, ["opencode", event], { stdio: ["pipe", "ignore", "ignore"] });
    child.on("error", () => {});
    const timer = setTimeout(() => child.kill(), 2000);
    timer.unref?.();
    child.on("exit", () => clearTimeout(timer));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify(payload));
  } catch {}
}

function setup(api) {
  let disposed = false;
  let selected;
  let title = "";
  const blockers = new Set();
  const parents = new Map();

  function root(id) {
    const seen = new Set();
    while (typeof id === "string" && !seen.has(id)) {
      seen.add(id);
      const session = api.data.session.get(id);
      const parent = session ? session.parentID : parents.get(id);
      if (!parent) return session || parents.has(id) ? id : undefined;
      id = parent;
    }
  }

  function current() {
    const route = api.ui.router.current();
    return route?.type === "session" ? root(route.sessionID) : undefined;
  }

  function name(id) {
    const value = api.data.session.get(id)?.title;
    return typeof value === "string" ? value.slice(0, 128) : "";
  }

  function dialogs() {
    send(blockers.size ? "AttentionRaise" : "AttentionClear", selected, {
      tool_use_id: "opencode-dialog",
    });
  }

  function sync() {
    if (disposed) return;
    const id = current();
    if (id !== selected) {
      if (selected) send("SessionEnd", selected);
      selected = id;
      blockers.clear();
      if (!id) return;
      title = name(id);
      send("SessionStart", id, title ? { session_name: title } : {});
      if (api.data.session.status(id) === "running") send("RunStart", id);
      return;
    }
    if (!id) return;
    const next = name(id);
    if (next && next !== title) {
      title = next;
      send("SessionStart", id, { session_name: title });
    }
  }

  function blocker(key, present) {
    const had = blockers.size > 0;
    if (present) blockers.add(key);
    else blockers.delete(key);
    if (had !== blockers.size > 0) dialogs();
  }

  function receive({ details: event }) {
    if (disposed) return;
    const data = event?.data;
    if (data == null) return;
    if (event.type === "session.created") parents.set(data.sessionID, data.parentID);
    sync();
    const id = event.type === "form.created" ? data.form?.sessionID : data.sessionID;
    if (!selected || root(id) !== selected) return;
    switch (event.type) {
      case "permission.asked":
        blocker(`permission:${data.id}`, true);
        break;
      case "permission.replied":
        blocker(`permission:${data.requestID}`, false);
        break;
      case "form.created":
        blocker(`form:${data.form?.id}`, true);
        break;
      case "form.replied":
      case "form.cancelled":
        blocker(`form:${data.id}`, false);
        break;
      case "session.execution.started":
        if (id === selected) send("RunStart", id);
        break;
      case "session.execution.succeeded":
        if (id === selected) send("RunEnd", id);
        break;
      case "session.execution.interrupted":
        if (id === selected) send("RunInterrupted", id);
        break;
      case "session.execution.failed":
        if (id === selected) {
          const error = data.error?.message ?? data.error;
          send("RunFailed", id, typeof error === "string" ? { error_message: error.slice(0, 512) } : {});
        }
        break;
      case "session.deleted":
        parents.delete(data.sessionID);
        break;
    }
  }

  const unsubscribe = api.data.listen(receive);
  sync();
  const poll = setInterval(sync, POLL_MS);
  poll.unref?.();
  return () => {
    disposed = true;
    clearInterval(poll);
    unsubscribe();
    if (selected) send("SessionEnd", selected);
  };
}

export default { id: "switchboard.opencode", setup };
