"use strict";

document.getElementById("theme-toggle").addEventListener("click", () => {
  const root = document.documentElement;
  const next = root.dataset.theme === "dark" ? "light" : "dark";
  root.dataset.theme = next;
  try { localStorage.setItem("sb-theme", next); } catch (_) {}
  const lock = document.head.querySelector('meta[name="darkreader-lock"]');
  if (next === "dark" && !lock) {
    const meta = document.createElement("meta");
    meta.name = "darkreader-lock";
    document.head.appendChild(meta);
  } else if (next === "light") {
    lock?.remove();
  }
});
