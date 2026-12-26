// Helpers shared by every DictaFlow window. Load before the page script.
window.DF = (() => {
  /** Resolve with `window.__TAURI__` once the IPC bridge is available (null after ~5 s). */
  async function tauri() {
    for (let i = 0; i < 50; i++) {
      if (window.__TAURI__?.core?.invoke) return window.__TAURI__;
      await new Promise((r) => setTimeout(r, 100));
    }
    return null;
  }

  function escapeHtml(s) {
    return String(s)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  // A file dropped on a window must not open in it.
  for (const type of ["dragover", "drop"]) addEventListener(type, (e) => e.preventDefault());

  const IS_MAC = /Mac/.test(navigator.platform);
  const PLATFORM = IS_MAC ? "macOS" : /Win/.test(navigator.platform) ? "Windows" : "Linux";
  // Pages are written for the Mac. `data-elsewhere` holds the text for other systems;
  // left empty, the element is only for Macs.
  if (!IS_MAC) {
    for (const el of document.querySelectorAll("[data-elsewhere]")) {
      if (el.dataset.elsewhere) el.textContent = el.dataset.elsewhere;
      else el.remove();
    }
  }

  const MAC_KEYS = { Alt: "Option", Meta: "Command" };

  /** "Option + Space" on macOS, "Alt + Space" elsewhere; `KeyD` → `D`. */
  function displayHotkey(h) {
    if (!h || !h.code) return "-";
    const parts = (h.modifiers || []).map((m) => (IS_MAC && MAC_KEYS[m]) || m);
    parts.push(h.code.replace(/^(Key|Digit)/, ""));
    return parts.join(" + ");
  }

  /** Show a status line; `kind` is "", "ok", or "err". */
  function setMsg(el, text = "", kind = "") {
    el.textContent = text;
    el.className = kind ? `msg ${kind}` : "msg";
  }

  return { PLATFORM, tauri, escapeHtml, displayHotkey, setMsg };
})();
