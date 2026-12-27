(async () => {
    const tauri = await DF.tauri();
    if (!tauri) return;
    const { invoke } = tauri.core;
    const { setMsg, escapeHtml, displayHotkey } = DF;

    const navButtons = document.querySelectorAll(".nav-btn");
    const panels = document.querySelectorAll(".panel");

    navButtons.forEach((btn) => {
      btn.addEventListener("click", () => {
        const id = btn.dataset.panel;
        navButtons.forEach((b) => b.removeAttribute("aria-current"));
        btn.setAttribute("aria-current", "page");
        panels.forEach((panel) => {
          panel.classList.toggle("active", panel.id === `panel-${id}`);
        });
        if (id === "vocabulary") loadVocabularyPanel();
      });
    });

    function showPanel(id) {
      document.getElementById(`nav-${id}`)?.click();
    }
    if (location.hash) showPanel(location.hash.slice(1));

    const currentEl = document.getElementById("current");
    const captureEl = document.getElementById("capture");
    const hkMsgEl = document.getElementById("hkMsg");
    const saveBtn = document.getElementById("save");
    const closeBtn = document.getElementById("close");
    const cleanupBackendEl = document.getElementById("cleanupBackend");
    const lmstudioUrlFieldEl = document.getElementById("lmstudioUrlField");
    const lmstudioBaseUrlEl = document.getElementById("lmstudioBaseUrl");
    const lmstudioUrlSaveBtn = document.getElementById("lmstudioUrlSave");
    const cleanupModelEl = document.getElementById("cleanupModel");
    const cleanupToggleEl = document.getElementById("cleanupToggle");
    const cleanupListEl = document.getElementById("cleanupList");
    const cleanupMsgEl = document.getElementById("cleanupMsg");
    const cleanupStatusEl = document.getElementById("cleanupStatus");
    const cleanupNoticeEl = document.getElementById("cleanupNotice");
    const cleanupModelLabelEl = document.getElementById("cleanupModelLabel");
    const cleanupHintEl = document.getElementById("cleanupHint");
    const cleanupSaveBtn = document.getElementById("cleanupSave");
    const cleanupRefreshBtn = document.getElementById("cleanupRefresh");
    const launchAtLoginEl = document.getElementById("launchAtLogin");
    const loginMsgEl = document.getElementById("loginMsg");

    const hudStyleEl = document.getElementById("hudStyle");
    const hudStyleMsgEl = document.getElementById("hudStyleMsg");
    const hudAlwaysOnTopEl = document.getElementById("hudAlwaysOnTop");
    const liveTranscriptEl = document.getElementById("liveTranscript");
    const resetHudPositionBtn = document.getElementById("resetHudPosition");
    const cursorHudStatusEl = document.getElementById("cursorHudStatus");
    const buildVersionEl = document.getElementById("buildVersion");
    const buildHashEl = document.getElementById("buildHash");

    const dictListEl = document.getElementById("dictList");
    const dictMsgEl = document.getElementById("dictMsg");
    const dictRefreshBtn = document.getElementById("dictRefresh");
    const corrFromEl = document.getElementById("corrFrom");
    const corrToEl = document.getElementById("corrTo");
    const corrAddBtn = document.getElementById("corrAdd");
    const vocabEl = document.getElementById("vocab");
    const vocabMsgEl = document.getElementById("vocabMsg");
    const vocabSaveBtn = document.getElementById("vocabSave");
    let vocabCurrent = "";

    let pending = null;
    let currentCleanupModel = "";
    let cleanupBackend = "ollama";

    async function loadCurrent() {
      try {
        const h = await invoke("get_hotkey");
        currentEl.textContent = displayHotkey(h);
        if (!(await invoke("check_hotkey"))) {
          setMsg(
            hkMsgEl,
            `${displayHotkey(h)} is not working. Another app may be using it. Pick another shortcut, or close that app and save this one again.`,
            "err"
          );
        }
      } catch (e) {
        currentEl.textContent = "(error)";
        console.error(e);
      }
    }
    loadCurrent();

    function formatBytes(bytes) {
      if (!bytes) return "";
      const units = ["B", "KB", "MB", "GB"];
      let value = bytes;
      let unit = 0;
      while (value >= 1024 && unit < units.length - 1) {
        value /= 1024;
        unit += 1;
      }
      return `${value.toFixed(unit === 0 ? 0 : 1)} ${units[unit]}`;
    }

    const setCleanupMessage = (text, kind) => setMsg(cleanupMsgEl, text, kind);
    const setLoginMessage = (text, kind) => setMsg(loginMsgEl, text, kind);
    const setDictMessage = (text, kind) => setMsg(dictMsgEl, text, kind);
    const setHudMessage = (text, kind) => setMsg(hudStyleMsgEl, text, kind);

    function cleanupIsLmStudio() {
      return cleanupBackendEl.value === "lmstudio";
    }

    const OLLAMA_DEFAULT_ITEM = { value: "gemma3:1b", meta: "DictaFlow default" };
    let comboItems = [OLLAMA_DEFAULT_ITEM];

    function renderComboList() {
      const selected = cleanupModelEl.value.trim();
      cleanupListEl.replaceChildren();
      for (const item of comboItems) {
        const row = document.createElement("div");
        row.className = "combo-item";
        row.setAttribute("role", "option");
        if (item.value === selected) row.classList.add("selected");
        const name = document.createElement("span");
        name.textContent = item.value;
        row.appendChild(name);
        if (item.meta) {
          const meta = document.createElement("span");
          meta.className = "meta";
          meta.textContent = item.meta;
          row.appendChild(meta);
        }
        row.addEventListener("mousedown", (e) => {
          e.preventDefault();
          cleanupModelEl.value = item.value;
          onCleanupModelInput();
          closeComboList();
          cleanupModelEl.focus();
        });
        cleanupListEl.appendChild(row);
      }
    }

    function openComboList() {
      renderComboList();
      cleanupListEl.classList.add("open");
      cleanupToggleEl.setAttribute("aria-expanded", "true");
      cleanupModelEl.setAttribute("aria-expanded", "true");
    }

    function closeComboList() {
      cleanupListEl.classList.remove("open");
      cleanupToggleEl.setAttribute("aria-expanded", "false");
      cleanupModelEl.setAttribute("aria-expanded", "false");
    }

    // Set the hint via safe DOM nodes (no innerHTML).
    function setCleanupHint(lm) {
      cleanupHintEl.replaceChildren();
      if (lm) {
        cleanupHintEl.textContent =
          "Pick a model loaded in LM Studio, or leave blank to use the first available. The server must be running with a model loaded.";
      } else {
        cleanupHintEl.append(
          "Type any Ollama model, or open the list to pick from installed ones. "
        );
        const b = document.createElement("b");
        b.textContent = "gemma3:1b";
        cleanupHintEl.append(b, " is always available as the DictaFlow default.");
      }
    }

    // Apply backend-specific labels/placeholders and show the URL field for LM Studio.
    function refreshCleanupFields() {
      const lm = cleanupIsLmStudio();
      lmstudioUrlFieldEl.style.display = lm ? "block" : "none";
      cleanupModelLabelEl.textContent = lm ? "LM Studio model" : "Model name";
      cleanupModelEl.placeholder = lm ? "(first available)" : "gemma3:1b";
      setCleanupHint(lm);
    }

    // Shown for as long as the engine in use may send dictations away from this computer.
    async function showCleanupNotice() {
      const warning = await invoke("get_cleanup_warning", { backend: cleanupBackend }).catch(String);
      cleanupNoticeEl.textContent = warning || "";
      cleanupNoticeEl.hidden = !warning;
    }

    // Ask before a choice that may send dictations away from this computer.
    async function agreesToCleanup(choice) {
      const warning = await invoke("get_cleanup_warning", choice);
      return !warning || DF.confirm(warning, "Use it");
    }

    // `cfg` is passed in when the caller already has a fresh cleanup config,
    // saving a round-trip (with LM Studio, each one can hit the server).
    async function loadCleanupModels(cfg = null) {
      cleanupModelEl.disabled = true;
      cleanupSaveBtn.disabled = true;
      cleanupModelEl.placeholder = "Loading…";
      setCleanupMessage("");
      const lm = cleanupIsLmStudio();
      const defaultItems = lm ? [] : [OLLAMA_DEFAULT_ITEM];
      let current = cfg?.model || "";
      try {
        const [freshCfg, models] = await Promise.all([
          cfg ?? invoke("get_cleanup_config"),
          invoke("list_cleanup_models"),
        ]);
        current = freshCfg.model || "";
        const names = new Set(defaultItems.map((i) => i.value));
        comboItems = defaultItems.slice();
        for (const model of models) {
          if (names.has(model.name)) continue;
          names.add(model.name);
          const size = lm ? "" : formatBytes(model.size);
          comboItems.push({ value: model.name, meta: model.cloud ? "on Ollama's servers" : size });
        }
        if (current && !names.has(current)) {
          setCleanupMessage(`Current: ${current} (manual model)`, "");
        } else if (!models.length) {
          setCleanupMessage(
            lm
              ? "No models reported. Load a model in LM Studio, then Refresh."
              : "Using DictaFlow default. You can also type any Ollama model name manually.",
            lm ? "" : "ok"
          );
        } else {
          setCleanupMessage(current ? `Current: ${current}` : "Using first available.", "ok");
        }
      } catch (err) {
        if (!cfg) {
          current = await invoke("get_cleanup_config").then((c) => c.model || "").catch(() => "");
        }
        comboItems = defaultItems.slice();
        setCleanupMessage(`${String(err)}. You can still type and save a model name manually.`, "err");
      }
      currentCleanupModel = current;
      cleanupModelEl.value = current;
      cleanupModelEl.placeholder = lm ? "(first available)" : "gemma3:1b";
      cleanupModelEl.disabled = false;
      cleanupSaveBtn.disabled = true;
      renderComboList();
      showCleanupNotice();
    }

    async function loadCleanupConfig() {
      let cfg = null;
      try {
        cfg = await invoke("get_cleanup_config");
        cleanupBackend = cfg.backend || "ollama";
        cleanupBackendEl.value = cleanupBackend;
        lmstudioBaseUrlEl.value = cfg.base_url || "";
      } catch (err) {
        cleanupBackendEl.value = "ollama";
      }
      refreshCleanupFields();
      await loadCleanupModels(cfg);
    }
    loadCleanupConfig();

    // How the last cleanup attempt went, including the one made at startup.
    function showCleanupStatus({ working, reason }) {
      if (working === null) {
        setMsg(cleanupStatusEl, "AI cleanup has not been checked yet.");
      } else if (working) {
        setMsg(cleanupStatusEl, "AI cleanup is working.", "ok");
      } else {
        setMsg(cleanupStatusEl, `Last AI cleanup failed. ${reason} Dictations still get rules cleanup.`, "err");
      }
    }
    invoke("get_cleanup_status").then(showCleanupStatus).catch(console.error);

    async function loadLaunchAtLogin() {
      try {
        launchAtLoginEl.checked = await invoke("get_launch_at_login");
      } catch (err) {
        setLoginMessage(String(err), "err");
      }
    }
    loadLaunchAtLogin();

    const DICT_EMPTY_HTML =
      '<div class="dict-empty">No corrections yet.<br>Add one above or fix pasted text after dictating.</div>';

    async function loadDictionary() {
      dictListEl.innerHTML = '<div class="dict-empty">Loading…</div>';
      setDictMessage("");
      try {
        const items = await invoke("list_dictionary");
        if (!items.length) {
          dictListEl.innerHTML = DICT_EMPTY_HTML;
          return;
        }
        dictListEl.innerHTML = "";
        for (const item of items) {
          const row = document.createElement("div");
          row.className = "dict-item";
          const pair = document.createElement("div");
          pair.className = "dict-pair";
          pair.innerHTML = `<span class="from">${escapeHtml(item.from)}</span><span class="arrow">→</span><span class="to">${escapeHtml(item.to)}</span>`;
          const del = document.createElement("button");
          del.type = "button";
          del.className = "dict-delete";
          del.textContent = "Remove";
          del.addEventListener("click", async () => {
            del.disabled = true;
            row.remove();
            try {
              await invoke("delete_dictionary_entry", { from: item.from });
              setDictMessage(`Removed ${item.from}.`, "ok");
              if (!dictListEl.childElementCount) {
                dictListEl.innerHTML = DICT_EMPTY_HTML;
              }
            } catch (err) {
              setDictMessage(String(err), "err");
              await loadDictionary();
            }
          });
          row.appendChild(pair);
          row.appendChild(del);
          dictListEl.appendChild(row);
        }
      } catch (err) {
        dictListEl.innerHTML = '<div class="dict-empty">Could not load corrections.</div>';
        setDictMessage(String(err), "err");
      }
    }

    async function loadVocabWords() {
      try {
        vocabCurrent = await invoke("get_vocabulary");
        vocabEl.value = vocabCurrent;
        vocabSaveBtn.disabled = true;
      } catch (err) {
        console.error(err);
      }
    }

    const learnWordsEl = document.getElementById("learnWords");
    const learnedListEl = document.getElementById("learnedList");
    const learnedMsgEl = document.getElementById("learnedMsg");

    async function loadLearned() {
      try {
        learnWordsEl.checked = await invoke("get_learn_words");
        const items = await invoke("list_learned");
        learnedListEl.replaceChildren(...items.map((item) => {
          const row = document.createElement("div");
          row.className = "dict-item";
          const pair = document.createElement("div");
          pair.className = "dict-pair";
          pair.innerHTML = item.replaces
            ? `<span class="from">${escapeHtml(item.heard)}</span><span class="arrow">→</span><span class="to">${escapeHtml(item.word)}</span>`
            : `<span class="to">${escapeHtml(item.word)}</span>`;
          pair.title = item.replaces
            ? "Replaced automatically"
            : `Heard as "${item.heard}". DictaFlow now listens for ${item.word}.`;
          const del = document.createElement("button");
          del.className = "dict-delete";
          del.type = "button";
          del.textContent = "Remove";
          del.addEventListener("click", async () => {
            try {
              await invoke("delete_learned", { heard: item.heard, word: item.word });
              await loadLearned();
              setMsg(learnedMsgEl, `Removed ${item.word}.`, "ok");
            } catch (err) {
              setMsg(learnedMsgEl, String(err), "err");
            }
          });
          row.append(pair, del);
          return row;
        }));
        if (!items.length) {
          learnedListEl.innerHTML = '<div class="dict-empty">Nothing learned yet.</div>';
        }
      } catch (err) {
        setMsg(learnedMsgEl, String(err), "err");
      }
    }

    learnWordsEl.addEventListener("change", async () => {
      try {
        const enabled = await invoke("set_learn_words", { enabled: learnWordsEl.checked });
        setMsg(
          learnedMsgEl,
          enabled
            ? "DictaFlow will learn from your fixes."
            : "DictaFlow won't learn new words. The ones below still apply.",
          "ok",
        );
      } catch (err) {
        learnWordsEl.checked = !learnWordsEl.checked;
        setMsg(learnedMsgEl, String(err), "err");
      }
    });

    function loadVocabularyPanel() {
      loadVocabWords();
      loadLearned();
      loadDictionary();
    }

    dictRefreshBtn.addEventListener("click", loadDictionary);

    corrAddBtn.addEventListener("click", async () => {
      const from = corrFromEl.value.trim();
      const to = corrToEl.value.trim();
      if (!from || !to) {
        setDictMessage("Enter both heard and wanted text.", "err");
        return;
      }
      corrAddBtn.disabled = true;
      setDictMessage("");
      try {
        await invoke("add_dictionary_entry", { from, to });
        corrFromEl.value = "";
        corrToEl.value = "";
        setDictMessage(`Added: ${from} → ${to}`, "ok");
        await loadDictionary();
      } catch (err) {
        setDictMessage(String(err), "err");
      } finally {
        corrAddBtn.disabled = false;
      }
    });

    vocabEl.addEventListener("input", () => {
      vocabSaveBtn.disabled = vocabEl.value.trim() === vocabCurrent.trim();
    });

    vocabSaveBtn.addEventListener("click", async () => {
      vocabSaveBtn.disabled = true;
      setMsg(vocabMsgEl);
      try {
        const saved = await invoke("set_vocabulary", { words: vocabEl.value });
        vocabCurrent = saved;
        vocabEl.value = saved;
        setMsg(vocabMsgEl, "Saved.", "ok");
      } catch (err) {
        setMsg(vocabMsgEl, String(err), "err");
        vocabSaveBtn.disabled = false;
      }
    });

    const MODIFIER_CODES = new Set([
      "ControlLeft", "ControlRight",
      "ShiftLeft", "ShiftRight",
      "AltLeft", "AltRight",
      "MetaLeft", "MetaRight",
    ]);

    function collectModifiers(e) {
      const out = [];
      if (e.ctrlKey) out.push("Control");
      if (e.altKey) out.push("Alt");
      if (e.shiftKey) out.push("Shift");
      if (e.metaKey) out.push("Meta");
      return out;
    }

    function onKeyDown(e) {
      e.preventDefault();
      e.stopPropagation();
      if (MODIFIER_CODES.has(e.code)) {
        const mods = collectModifiers(e);
        captureEl.textContent = mods.length ? displayHotkey({ code: "…", modifiers: mods }) : "…";
        return;
      }
      const modifiers = collectModifiers(e);
      pending = { code: e.code, modifiers };
      captureEl.textContent = displayHotkey(pending);
      captureEl.classList.remove("recording");
      saveBtn.disabled = false;
      setMsg(hkMsgEl);
      captureEl.blur();
    }

    captureEl.addEventListener("focus", () => {
      captureEl.classList.add("recording");
      captureEl.textContent = "Press keys…";
    });
    captureEl.addEventListener("blur", () => {
      captureEl.classList.remove("recording");
      if (!pending) captureEl.textContent = "Click here, then press keys…";
    });
    captureEl.addEventListener("click", () => captureEl.focus());
    captureEl.addEventListener("keydown", onKeyDown);

    saveBtn.addEventListener("click", async () => {
      if (!pending) return;
      saveBtn.disabled = true;
      setMsg(hkMsgEl);
      try {
        const saved = await invoke("set_hotkey", { hotkey: pending });
        currentEl.textContent = displayHotkey(saved);
        setMsg(hkMsgEl, "Saved.", "ok");
        pending = null;
        captureEl.textContent = "Click here, then press keys…";
        saveBtn.disabled = true;
      } catch (err) {
        setMsg(hkMsgEl, String(err), "err");
        saveBtn.disabled = false;
      }
    });

    function onCleanupModelInput() {
      const value = cleanupModelEl.value.trim();
      // LM Studio allows an empty model (= first available); Ollama requires one.
      const sameAsCurrent = value === currentCleanupModel;
      cleanupSaveBtn.disabled = sameAsCurrent || (!cleanupIsLmStudio() && !value);
      setCleanupMessage(
        sameAsCurrent && value ? `Current: ${currentCleanupModel}` : "",
        sameAsCurrent && value ? "ok" : ""
      );
    }
    cleanupModelEl.addEventListener("input", onCleanupModelInput);
    cleanupModelEl.addEventListener("focus", openComboList);
    cleanupToggleEl.addEventListener("click", (e) => {
      e.preventDefault();
      if (cleanupListEl.classList.contains("open")) {
        closeComboList();
      } else {
        openComboList();
        cleanupModelEl.focus();
      }
    });
    document.addEventListener("click", (e) => {
      if (!e.target.closest(".combo-wrap")) closeComboList();
    });
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape") closeComboList();
    });

    // Switching engine persists immediately and reloads that backend's models.
    cleanupBackendEl.addEventListener("change", async () => {
      setCleanupMessage("Switching…");
      const choice = {
        backend: cleanupBackendEl.value,
        baseUrl: cleanupIsLmStudio() ? lmstudioBaseUrlEl.value.trim() : null,
      };
      try {
        if (!(await agreesToCleanup(choice))) {
          cleanupBackendEl.value = cleanupBackend;
          setCleanupMessage("");
          return;
        }
        const cfg = await invoke("set_cleanup_backend", choice);
        cleanupBackend = cfg.backend;
        cleanupBackendEl.value = cfg.backend;
        lmstudioBaseUrlEl.value = cfg.base_url || "";
        refreshCleanupFields();
        await loadCleanupModels(cfg);
      } catch (err) {
        setCleanupMessage(String(err), "err");
      }
    });

    // Applying a new LM Studio URL re-points the backend, then reloads models.
    lmstudioUrlSaveBtn.addEventListener("click", async () => {
      setCleanupMessage("Applying…");
      const choice = { backend: "lmstudio", baseUrl: lmstudioBaseUrlEl.value.trim() };
      try {
        if (!(await agreesToCleanup(choice))) {
          lmstudioBaseUrlEl.value = (await invoke("get_cleanup_config")).base_url;
          setCleanupMessage("");
          return;
        }
        const cfg = await invoke("set_cleanup_backend", choice);
        lmstudioBaseUrlEl.value = cfg.base_url || "";
        await loadCleanupModels(cfg);
      } catch (err) {
        setCleanupMessage(String(err), "err");
      }
    });

    cleanupSaveBtn.addEventListener("click", async () => {
      cleanupSaveBtn.disabled = true;
      setCleanupMessage("");
      const model = cleanupModelEl.value.trim();
      try {
        // With LM Studio, only the server decides where dictations go.
        if (cleanupBackend === "ollama" && !(await agreesToCleanup({ backend: "ollama", model }))) {
          cleanupModelEl.value = currentCleanupModel;
          return;
        }
        const saved = await invoke("set_cleanup_model", { model });
        currentCleanupModel = saved;
        cleanupModelEl.value = saved;
        setCleanupMessage(saved ? `Saved: ${saved}` : "Saved: (first available)", "ok");
        showCleanupNotice();
      } catch (err) {
        setCleanupMessage(String(err), "err");
        cleanupSaveBtn.disabled = false;
      }
    });

    cleanupRefreshBtn.addEventListener("click", () => loadCleanupModels());

    launchAtLoginEl.addEventListener("change", async () => {
      launchAtLoginEl.disabled = true;
      setLoginMessage("");
      try {
        const enabled = await invoke("set_launch_at_login", { enabled: launchAtLoginEl.checked });
        launchAtLoginEl.checked = enabled;
        setLoginMessage(enabled ? "Enabled." : "Disabled.", "ok");
      } catch (err) {
        launchAtLoginEl.checked = !launchAtLoginEl.checked;
        setLoginMessage(String(err), "err");
      } finally {
        launchAtLoginEl.disabled = false;
      }
    });

    closeBtn.addEventListener("click", () => {
      invoke("close_settings").catch(() => {});
    });

    const axStatusEl = document.getElementById("axStatus");
    const axNameEl = document.getElementById("axName");
    const axRequestEl = document.getElementById("axRequest");
    const axOpenEl = document.getElementById("axOpen");

    async function refreshAx() {
      try {
        const { access, name, add_by_hand } = await invoke("check_accessibility");
        const [text, kind] = {
          all: ["Granted", "ok"],
          chosen: ["Only the apps you chose", "pending"],
          missing: ["Not granted", "err"],
        }[access];
        axStatusEl.textContent = text;
        axStatusEl.className = `badge ${kind}`;
        axNameEl.textContent = name;
        axRequestEl.textContent = add_by_hand ? "Open System Settings" : "Request access";
        axOpenEl.hidden = add_by_hand;
        document.getElementById("axSteps").hidden = add_by_hand;
        document.getElementById("axAddSteps").hidden = !add_by_hand;
      } catch (e) {
        axStatusEl.textContent = "Error checking";
        axStatusEl.className = "badge err";
      }
    }

    refreshAx();
    // Back from System Settings.
    window.addEventListener("focus", refreshAx);

    axRequestEl.addEventListener("click", async () => {
      try {
        await invoke("prompt_accessibility");
        setTimeout(refreshAx, 500);
      } catch (e) {
        console.error(e);
      }
    });
    document.getElementById("axRecheck").addEventListener("click", refreshAx);
    axOpenEl.addEventListener("click", () => {
      invoke("open_accessibility_settings").catch(() => {});
    });
    document.getElementById("micOpen").addEventListener("click", () => {
      invoke("open_microphone_settings").catch(() => {});
    });

    if (tauri.event?.listen) {
      // Track unlisten handles so re-opening Settings doesn't stack duplicate listeners.
      const unlistens = [];
      const track = (p) => p.then((un) => unlistens.push(un)).catch(() => {});
      track(tauri.event.listen("speech_model", (e) => showSpeechModel(e.payload)));
      track(tauri.event.listen("cleanup_status", (e) => showCleanupStatus(e.payload)));
      track(tauri.event.listen("learned_changed", loadLearned));
      track(tauri.event.listen("show_panel", (e) => showPanel(e.payload)));
      window.addEventListener("beforeunload", () => {
        for (const un of unlistens) {
          try { un(); } catch (_) {}
        }
      });
    }

    async function loadHudStyle() {
      try {
        const [style, alwaysOnTop, liveTranscript] = await Promise.all([
          invoke("get_hud_style"),
          invoke("get_hud_always_on_top"),
          invoke("get_live_transcript"),
        ]);
        hudStyleEl.value = style;
        hudAlwaysOnTopEl.checked = alwaysOnTop;
        liveTranscriptEl.checked = liveTranscript;
        refreshCursorHudStatus();
      } catch (err) {
        console.error(err);
      }
    }
    loadHudStyle();

    hudAlwaysOnTopEl.addEventListener("change", async () => {
      setHudMessage();
      try {
        const enabled = await invoke("set_hud_always_on_top", { enabled: hudAlwaysOnTopEl.checked });
        hudAlwaysOnTopEl.checked = enabled;
        setHudMessage(
          enabled ? "HUD stays above other windows." : "HUD only floats up while dictating.",
          "ok"
        );
      } catch (err) {
        setHudMessage(String(err), "err");
      }
    });

    resetHudPositionBtn.addEventListener("click", async () => {
      setHudMessage();
      resetHudPositionBtn.disabled = true;
      try {
        await invoke("reset_hud_position");
        setHudMessage("Pill moved to default position.", "ok");
      } catch (err) {
        setHudMessage(String(err), "err");
      } finally {
        resetHudPositionBtn.disabled = false;
      }
    });

    liveTranscriptEl.addEventListener("change", async () => {
      setHudMessage();
      try {
        const enabled = await invoke("set_live_transcript", { enabled: liveTranscriptEl.checked });
        liveTranscriptEl.checked = enabled;
        setHudMessage(enabled ? "Live transcript on." : "Live transcript off.", "ok");
      } catch (err) {
        setHudMessage(String(err), "err");
      }
    });

    hudStyleEl.addEventListener("change", async () => {
      setHudMessage();
      try {
        const saved = await invoke("set_hud_style", { style: hudStyleEl.value });
        hudStyleEl.value = saved;
        const label = { notch: "Notch", cursor: "Cursor" }[saved] || "Classic";
        setHudMessage(`${label} style.`, "ok");
        refreshCursorHudStatus();
      } catch (err) {
        setHudMessage(String(err), "err");
      }
    });

    // --- Transcription backend ---

    const asrLanguageEl = document.getElementById("asrLanguage");
    const asrTranslateEl = document.getElementById("asrTranslate");
    const asrBackendEl = document.getElementById("asrBackend");
    const asrLocalFieldsEl = document.getElementById("asrLocalFields");
    const asrCloudFieldsEl = document.getElementById("asrCloudFields");
    const asrApiKeyEl = document.getElementById("asrApiKey");
    const asrModelEl = document.getElementById("asrModel");
    const asrHintEl = document.getElementById("asrHint");
    const asrMsgEl = document.getElementById("asrMsg");
    const asrSaveBtn = document.getElementById("asrSave");
    const autoSubmitEl = document.getElementById("autoSubmit");

    let asrCurrent = { backend: "local", model: "", hasKey: false };

    const ASR_HINTS = {
      groq: "Get a key at console.groq.com. Default model: whisper-large-v3.",
      openai: "Get a key at platform.openai.com. Default model: gpt-4o-transcribe.",
    };
    const ASR_MODELS = {
      groq: ["whisper-large-v3", "whisper-large-v3-turbo", "distil-whisper-large-v3-en"],
      openai: ["gpt-4o-transcribe", "gpt-4o-mini-transcribe", "whisper-1"],
    };

    const setAsrMessage = (text, kind) => setMsg(asrMsgEl, text, kind);

    function asrIsCloud() {
      return asrBackendEl.value !== "local";
    }

    function populateAsrModels(provider, selected) {
      asrModelEl.innerHTML = "";
      const list = ASR_MODELS[provider] || [];
      for (const m of list) {
        const opt = document.createElement("option");
        opt.value = m;
        opt.textContent = m;
        asrModelEl.appendChild(opt);
      }
      asrModelEl.value = selected && list.includes(selected) ? selected : (list[0] || "");
    }

    function asrDirty() {
      const model = asrIsCloud() ? asrModelEl.value : "";
      const typedNewKey = asrApiKeyEl.value.trim() !== "";
      return (
        asrBackendEl.value !== asrCurrent.backend ||
        model !== (asrCurrent.model || "") ||
        typedNewKey
      );
    }

    function updateAsrSaveState() {
      // A stored key counts — blank field then means "keep existing".
      const needsKey = asrIsCloud() && !asrCurrent.hasKey && !asrApiKeyEl.value.trim();
      asrSaveBtn.disabled = needsKey || !asrDirty();
    }

    function refreshAsrFields() {
      const cloud = asrIsCloud();
      asrLocalFieldsEl.style.display = cloud ? "none" : "block";
      asrCloudFieldsEl.style.display = cloud ? "block" : "none";
      if (cloud) {
        populateAsrModels(asrBackendEl.value, asrModelEl.value);
        asrHintEl.textContent = ASR_HINTS[asrBackendEl.value] || "";
      }
      updateAsrSaveState();
    }

    async function loadAsrConfig() {
      try {
        const cfg = await invoke("get_transcription_config");
        const provider = cfg.backend === "local" ? "groq" : cfg.backend;
        populateAsrModels(provider, cfg.model || cfg.resolved_model);
        asrBackendEl.value = cfg.backend;
        // The raw key never leaves the backend — show only a masked hint as placeholder.
        asrApiKeyEl.value = "";
        asrApiKeyEl.placeholder = cfg.has_key
          ? `${cfg.api_key_hint} · saved (leave blank to keep)`
          : "Paste your API key";
        asrCurrent = {
          backend: cfg.backend,
          model: cfg.backend === "local" ? "" : asrModelEl.value,
          hasKey: !!cfg.has_key,
        };
        // The local model can't translate. Switching engine can change the language in use.
        asrTranslateEl.disabled = cfg.backend === "local";
        asrTranslateEl.textContent = asrTranslateEl.disabled
          ? "Translate anything → English (needs Groq or OpenAI)"
          : "Translate anything → English";
        await loadAsrLanguage();
        refreshAsrFields();
      } catch (err) {
        setAsrMessage(String(err), "err");
      }
    }
    loadAsrConfig();

    asrBackendEl.addEventListener("change", refreshAsrFields);
    asrApiKeyEl.addEventListener("input", updateAsrSaveState);
    asrModelEl.addEventListener("change", updateAsrSaveState);

    asrSaveBtn.addEventListener("click", async () => {
      asrSaveBtn.disabled = true;
      setAsrMessage("Saving…");
      try {
        const backend = await invoke("set_transcription_config", {
          backend: asrBackendEl.value,
          apiKey: asrApiKeyEl.value.trim(),
          model: asrIsCloud() ? asrModelEl.value : "",
        });
        setAsrMessage(
          backend === "local"
            ? "Using local Whisper (offline)."
            : `Using ${backend} API. Audio will be sent to the cloud on each dictation.`,
          "ok"
        );
        // Groq and OpenAI don't use the local model, so its download is no longer offered.
        refreshSpeechModel();
        // Reload from the backend so state reflects what was actually stored
        // (confirmed model, key field cleared, has_key refreshed).
        await loadAsrConfig();
      } catch (err) {
        setAsrMessage(String(err), "err");
        updateAsrSaveState();
      }
    });

    // --- Local speech model ---

    const speechModelEl = document.getElementById("speechModel");
    const modelDownloadCard = document.getElementById("modelDownloadCard");
    const modelDownloadIntro = document.getElementById("modelDownloadIntro");
    const modelDownloadBar = document.getElementById("modelDownloadBar");
    const modelDownloadMeta = document.getElementById("modelDownloadMeta");
    const modelDownloadRetry = document.getElementById("modelDownloadRetry");
    let speechModelInUse; // undefined until the first status arrives

    function showSpeechModel({ models, chosen, in_use: inUse, progress }) {
      if (!speechModelEl.options.length) {
        models.forEach((m, i) => {
          speechModelEl.add(new Option(`${m.name} — ${m.size}${i === 0 ? " (default)" : ""}`, m.file));
        });
      }
      speechModelEl.value = chosen;
      const model = models.find((m) => m.file === chosen);

      const percent = progress.percent || 0;
      modelDownloadCard.hidden = progress.state === "idle";
      modelDownloadIntro.textContent = inUse
        ? `Dictation keeps using the model you have until this one (${model.size}) is ready.`
        : `The speech model (${model.size}) downloads once. Dictation works after that.`;
      modelDownloadBar.style.width = `${percent}%`;
      modelDownloadMeta.textContent = progress.message || `Downloading… ${percent}%`;
      modelDownloadRetry.hidden = progress.state !== "failed";

      // Say when a switch is done, but not just because Settings was opened.
      if (speechModelInUse !== undefined && inUse !== speechModelInUse && inUse === chosen) {
        setAsrMessage(`Now using the ${model.name.toLowerCase()} speech model.`, "ok");
      }
      speechModelInUse = inUse;
    }

    const refreshSpeechModel = () => invoke("get_speech_model").then(showSpeechModel).catch(console.error);
    refreshSpeechModel();

    speechModelEl.addEventListener("change", async () => {
      setAsrMessage();
      try {
        showSpeechModel(await invoke("set_speech_model", { file: speechModelEl.value }));
      } catch (err) {
        setAsrMessage(String(err), "err");
        refreshSpeechModel();
      }
    });
    modelDownloadRetry.addEventListener("click", () => invoke("retry_model_download"));

    // Language (applies to local + cloud, saves instantly)
    async function loadAsrLanguage() {
      try {
        asrLanguageEl.value = await invoke("get_transcription_language");
      } catch (err) {
        console.error(err);
      }
    }
    asrLanguageEl.addEventListener("change", async () => {
      try {
        const saved = await invoke("set_transcription_language", { language: asrLanguageEl.value });
        asrLanguageEl.value = saved;
        setAsrMessage("Language updated.", "ok");
      } catch (err) {
        setAsrMessage(String(err), "err");
      }
    });

    // Auto-submit (press Enter after paste)
    async function loadAutoSubmit() {
      try {
        autoSubmitEl.checked = await invoke("get_auto_submit");
      } catch (err) {
        console.error(err);
      }
    }
    loadAutoSubmit();
    autoSubmitEl.addEventListener("change", async () => {
      try {
        const enabled = await invoke("set_auto_submit", { enabled: autoSubmitEl.checked });
        autoSubmitEl.checked = enabled;
        setAsrMessage(enabled ? "Auto-send on: Enter is pressed after paste." : "Auto-send off.", "ok");
      } catch (err) {
        autoSubmitEl.checked = !autoSubmitEl.checked;
        setAsrMessage(String(err), "err");
      }
    });

    // Keep recordings (off: only failed dictations keep their audio)
    const saveRecordingsEl = document.getElementById("saveRecordings");
    const afterMsgEl = document.getElementById("afterMsg");
    invoke("get_save_recordings")
      .then((enabled) => { saveRecordingsEl.checked = enabled; })
      .catch((err) => setMsg(afterMsgEl, String(err), "err"));
    saveRecordingsEl.addEventListener("change", async () => {
      const question =
        "Turning this off also deletes the audio kept so far. Dictations that failed keep theirs, so you can retry them.";
      if (!saveRecordingsEl.checked && !(await DF.confirm(question, "Turn off and delete"))) {
        saveRecordingsEl.checked = true;
        return;
      }
      try {
        const enabled = await invoke("set_save_recordings", { enabled: saveRecordingsEl.checked });
        setMsg(
          afterMsgEl,
          enabled
            ? "New dictations will keep their audio."
            : "The saved audio is gone, and new dictations won't keep theirs.",
          "ok"
        );
      } catch (err) {
        saveRecordingsEl.checked = await invoke("get_save_recordings");
        setMsg(afterMsgEl, String(err), "err");
      }
    });

    // How long History keeps dictations ("" = the last 500, "0" = History is off)
    const historyDaysEl = document.getElementById("historyDays");
    const historyMsgEl = document.getElementById("historyMsg");
    let historyDays = "";
    async function loadHistoryDays() {
      historyDays = String((await invoke("get_history_days")) ?? "");
      historyDaysEl.value = historyDays;
    }
    loadHistoryDays().catch((err) => setMsg(historyMsgEl, String(err), "err"));
    historyDaysEl.addEventListener("change", async () => {
      const value = historyDaysEl.value;
      const age = (days) => (days === "" ? Infinity : Number(days));
      const days = value === "1" ? "1 day" : `${value} days`;
      const question =
        value === "0"
          ? "This deletes the dictations in History and their audio, and new ones won't be kept. Dictations that failed stay, so you can retry them. This can't be undone."
          : `This deletes the dictations older than ${days} and their audio, now and from here on. This can't be undone.`;
      if (age(value) < age(historyDays) && !(await DF.confirm(question, "Delete"))) {
        historyDaysEl.value = historyDays;
        return;
      }
      try {
        await invoke("set_history_days", { days: value === "" ? null : Number(value) });
        historyDays = value;
        const done =
          value === "" ? "History keeps your last 500 dictations."
          : value === "0" ? "History is off."
          : `Dictations leave History after ${days}.`;
        setMsg(historyMsgEl, done, "ok");
      } catch (err) {
        setMsg(historyMsgEl, String(err), "err");
        await loadHistoryDays();
      }
    });

    // Automatic update checks (hidden where the app doesn't update itself)
    const updateChecksEl = document.getElementById("updateChecks");
    invoke("get_update_checks")
      .then((enabled) => {
        document.getElementById("updateChecksRow").hidden = enabled === null;
        updateChecksEl.checked = !!enabled;
      })
      .catch(console.error);
    updateChecksEl.addEventListener("change", async () => {
      try {
        await invoke("set_update_checks", { enabled: updateChecksEl.checked });
        setLoginMessage(
          updateChecksEl.checked
            ? "DictaFlow will look for updates."
            : "Update checks are off. You can still check from the DictaFlow menu.",
          "ok"
        );
      } catch (err) {
        updateChecksEl.checked = !updateChecksEl.checked;
        setLoginMessage(String(err), "err");
      }
    });

    async function refreshCursorHudStatus() {
      const style = hudStyleEl.value;
      if (style !== "cursor") {
        cursorHudStatusEl.hidden = true;
        return;
      }
      try {
        const status = await invoke("get_cursor_hud_status");
        cursorHudStatusEl.hidden = false;
        cursorHudStatusEl.textContent =
          status === "ready"
            ? "Cursor tracking: ready"
            : "Cursor tracking: unavailable — pill may appear on the wrong screen";
      } catch {
        cursorHudStatusEl.hidden = true;
      }
    }

    async function loadBuildInfo() {
      try {
        const info = await invoke("get_build_info");
        buildVersionEl.textContent = info.version;
        buildHashEl.textContent = info.git_hash;
      } catch {
        buildVersionEl.textContent = "?";
        buildHashEl.textContent = "?";
      }
    }

    loadBuildInfo();
})();
