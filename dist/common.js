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

  /** Show a status line; `kind` is "", "ok", "warn", or "err". */
  function setMsg(el, text = "", kind = "") {
    el.textContent = text;
    el.className = kind ? `msg ${kind}` : "msg";
  }

  /**
   * Ask before doing something; resolves to whether the user agreed. The built-in
   * `confirm()` never shows on a Mac, where it always answers no.
   */
  function confirm(text, action) {
    const dialog = document.createElement("dialog");
    dialog.setAttribute("aria-label", text);
    dialog.style.cssText =
      "max-width: 340px; padding: 18px; background: #2a2a31; color: #ececf0; " +
      "border: 1px solid #4a4a52; border-radius: 10px; font-size: 13px; line-height: 1.45";
    const question = document.createElement("p");
    question.textContent = text;
    question.style.margin = "0 0 16px";
    const buttons = document.createElement("div");
    buttons.style.cssText = "display: flex; justify-content: flex-end; gap: 8px";
    for (const [label, answer] of [["Cancel", ""], [action, "yes"]]) {
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = label;
      button.addEventListener("click", () => dialog.close(answer));
      buttons.append(button);
    }
    dialog.append(question, buttons);
    document.body.append(dialog);
    dialog.showModal();
    return new Promise((resolve) => {
      // Esc closes it too, without an answer.
      dialog.addEventListener("close", () => {
        dialog.remove();
        resolve(dialog.returnValue === "yes");
      });
    });
  }

  return { PLATFORM, tauri, escapeHtml, displayHotkey, setMsg, confirm };
})();
