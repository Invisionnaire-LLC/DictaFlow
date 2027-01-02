(async () => {
  const tauri = await DF.tauri();
  if (!tauri) return;
  const { invoke } = tauri.core;
  const { setMsg } = DF;
  const $ = (id) => document.getElementById(id);

  const STEPS = [
    ["ending", "Finishing the recording", "#338ced"],
    ["speech", "Turning speech into text", "#e76624"],
    ["cleanup", "Cleaning up", "#00a888"],
    ["paste", "Pasting", "#d28e05"],
  ];
  const PROBLEMS = [
    ["not_transcribed", "not transcribed", "The recording could not be turned into text."],
    ["not_pasted", "not pasted", "The text was ready, but it did not get into your app."],
    ["no_speech", "no speech heard", "The recording had no words in it."],
    ["little_text", "very little text for the length of the recording", "Some words may be missing."],
  ];
  const FEW_DICTATIONS = 20;
  const MAX_READING_SECS = 55;

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  const count = (n, one, many = `${one}s`) => `${n.toLocaleString()} ${n === 1 ? one : many}`;
  const seconds = (ms, digits = 1) => `${(ms / 1000).toFixed(digits)} s`;
  const fixes = (row) =>
    row.checked && row.checked_words ? ((row.fixed_words / row.checked_words) * 100).toFixed(1) : "–";

  // ---- Numbers ----

  function tile(title, value, note) {
    const card = el("div", "card stat-tile");
    card.append(el("div", "card-title", title), el("div", "stat-value", value));
    if (note) card.append(el("p", "hint", note));
    return card;
  }

  function renderTiles(all) {
    $("statTiles").replaceChildren(
      tile(
        "Text appears after",
        all.wait_ms ? seconds(all.wait_ms.typical) : "–",
        all.wait_ms && `slow ones: ${seconds(all.wait_ms.slow)}`,
      ),
      tile("Words dictated", all.words.toLocaleString(), `in ${count(all.dictations, "dictation")}`),
      tile("Words per minute", all.words_per_minute == null ? "–" : String(Math.round(all.words_per_minute))),
      tile(
        "Fixes per 100 words",
        fixes(all),
        all.checked
          ? `based on ${all.checked.toLocaleString()} of ${count(all.dictations, "dictation")}`
          : "no dictation could be checked yet",
      ),
    );
  }

  function renderSteps(steps) {
    $("statStepsCard").hidden = !steps;
    if (!steps) return;
    $("statBar").replaceChildren(
      ...STEPS.filter(([key]) => steps[key] > 0).map(([key, name, color]) => {
        const part = el("span");
        part.style.background = color;
        part.style.flex = `${steps[key]} 0 0`;
        part.title = `${name}: ${stepTime(steps[key])}`;
        return part;
      }),
    );
    $("statLegend").replaceChildren(
      ...STEPS.map(([key, name, color]) => {
        const item = el("li");
        const swatch = el("span", "stat-swatch");
        swatch.style.background = color;
        item.append(swatch, `${name} `, el("b", "", stepTime(steps[key])));
        return item;
      }),
    );
  }

  const stepTime = (ms) => (ms < 50 ? "under 0.1 s" : seconds(ms));

  function renderTable(box, firstHeading, rows) {
    if (!rows.length) {
      box.replaceChildren(el("div", "dict-empty", "Nothing to compare yet."));
      return;
    }
    const table = el("table", "stat-table");
    const head = el("tr");
    const headings = [firstHeading, "Dictations", "Text appears after", "Speech to text", "Fixes per 100 words", "Problems"];
    for (const text of headings) {
      const th = el("th", "", text);
      th.scope = "col";
      head.append(th);
    }
    const body = el("tbody");
    for (const row of rows) {
      const tr = el("tr");
      const name = el("th", "", row.name || "Unknown");
      name.scope = "row";
      if (row.dictations < FEW_DICTATIONS) {
        name.append(el("span", "stat-sub", "few dictations, so not very reliable yet"));
      }
      const wait = el("td", "", row.wait_ms ? seconds(row.wait_ms.typical) : "–");
      if (row.wait_ms) wait.append(el("span", "stat-sub", `slow: ${seconds(row.wait_ms.slow)}`));
      tr.append(
        name,
        el("td", "", row.dictations.toLocaleString()),
        wait,
        el("td", "", row.speech_ms ? seconds(row.speech_ms.typical) : "–"),
        el("td", "", fixes(row)),
        el("td", "", (row.not_transcribed + row.not_pasted + row.little_text).toLocaleString()),
      );
      body.append(tr);
    }
    const thead = el("thead");
    thead.append(head);
    table.append(thead, body);
    box.replaceChildren(table);
  }

  function renderProblems(all) {
    const items = PROBLEMS.filter(([key]) => all[key] > 0).map(([key, name, why]) => {
      const item = el("li");
      item.append(el("strong", "", `${all[key].toLocaleString()} ${name}`), el("span", "stat-sub", why));
      return item;
    });
    $("statProblems").replaceChildren(
      ...(items.length ? items : [el("li", "", "No problems in this period. Everything worked.")]),
    );
  }

  function renderLearned({ all, learned }) {
    $("statLearnedCard").hidden = false;
    $("statCorrected").textContent = `${count(all.corrected, "word was", "words were")} corrected for you.`;
    $("statLearned").replaceChildren(
      ...learned.map(({ heard, word, times, replaces }) => {
        const item = el("div", "dict-item");
        const pair = el("div", "dict-pair");
        pair.append(el("span", "from", heard), el("span", "arrow", "→"), el("span", "to", word));
        const note = `fixed ${count(times, "time")}${replaces ? ", now corrected automatically" : ""}`;
        pair.append(el("span", "stat-sub", note));
        item.append(pair);
        return item;
      }),
    );
    if (!learned.length) {
      $("statLearned").append(el("div", "dict-empty", "No misheard words yet. Words you fix will show up here."));
    }
  }

  let latestLoad = 0;
  async function loadStats() {
    const load = ++latestLoad;
    try {
      const stats = await invoke("get_stats", { days: Number($("statDays").value) });
      if (load !== latestLoad) return;
      const { all } = stats;
      setMsg($("statMsg"));
      $("statEmpty").hidden = all.dictations > 0;
      $("statNumbers").hidden = !all.dictations;
      if (all.dictations) {
        renderTiles(all);
        renderSteps(all.steps_ms);
        renderTable($("statModels"), "Model", stats.models);
        renderTable($("statMicrophones"), "Microphone", stats.microphones);
        renderProblems(all);
      }
      renderLearned(stats);
    } catch (e) {
      if (load !== latestLoad) return;
      // Numbers of another period must not stay under the one now chosen.
      for (const id of ["statEmpty", "statNumbers", "statLearnedCard"]) $(id).hidden = true;
      setMsg($("statMsg"), `Could not load the statistics: ${e}`, "err");
    }
  }

  // ---- Model test ----

  let passages = [];
  let testModels = [];
  let testState = "idle"; // "idle" | "starting" | "reading" | "testing"
  let timer = null;

  function setTestState(state) {
    testState = state;
    clearInterval(timer);
    const reading = state === "reading";
    // Screen readers must not talk over the reading every second.
    $("testMsg").setAttribute("aria-live", reading ? "off" : "polite");
    const busy = state === "starting" || state === "testing";
    $("testStart").textContent = reading || state === "testing" ? "Done" : "Start reading";
    $("testStart").disabled = busy || !passages.length || !testModels.length;
    $("testCancel").hidden = state === "idle";
    $("testCancel").disabled = busy;
    $("testPassage").disabled = state !== "idle";
  }

  function showPassage() {
    const passage = passages.find((p) => p.id === $("testPassage").value);
    $("testText").textContent = passage?.text ?? "";
    $("testText").lang = passage?.id ?? "";
  }

  function mistakeText({ said, heard }) {
    if (!said) return `added: ${heard}`;
    if (!heard) return `left out: ${said}`;
    return `${said} → ${heard}`;
  }

  function renderTest(test) {
    $("testResult").hidden = !test;
    if (!test) return;
    const language = passages.find((p) => p.id === test.passage)?.language ?? test.passage;
    $("testWhen").textContent = `Last test: ${new Date(test.at).toLocaleString()}, ${language}`;

    const finished = test.models.filter((m) => !m.error);
    const [best] = finished.length > 1
      ? finished.sort((a, b) => a.wrong - b.wrong || a.speech_ms - b.speech_ms)
      : [];
    $("testModels").replaceChildren(
      ...test.models.map((model) => {
        const box = el("div", model === best ? "stat-result best" : "stat-result");
        if (model === best) box.append(el("span", "best-mark", "✓ Best"));
        box.append(el("strong", "", model.name));
        if (model.error) {
          box.append(el("div", "msg err", `Could not be tested: ${model.error}`));
          return box;
        }
        // Rounded down, so that one mistake never shows as 100%.
        const right = test.words ? Math.max(0, Math.floor((1 - model.wrong / test.words) * 100)) : 0;
        box.append(
          el("div", "stat-value", `${right}% right`),
          el("div", "", `${model.wrong} of ${count(test.words, "word")} wrong`),
          el("div", "", `Took ${seconds(model.speech_ms, 2)}`),
        );
        const list = el("ul", "stat-list");
        list.append(...model.mistakes.map((m) => el("li", "", mistakeText(m))));
        if (model.mistakes.length) box.append(list);
        return box;
      }),
    );
  }

  async function loadTest() {
    if (testState !== "idle") return;
    try {
      const info = await invoke("get_model_test");
      if (testState !== "idle") return;
      passages = info.passages;
      testModels = info.models;
      const select = $("testPassage");
      const wanted = select.value || navigator.language.split("-")[0];
      select.replaceChildren(...passages.map((p) => new Option(p.language, p.id)));
      if (passages.some((p) => p.id === wanted)) select.value = wanted;
      showPassage();
      $("testHint").hidden = testModels.length > 1;
      $("testHint").textContent = testModels.length
        ? `Only ${testModels[0]} is on this computer. To compare, download another model under Models.`
        : "There is no speech model on this computer yet. Download one under Models.";
      renderTest(info.last);
      setTestState("idle");
    } catch (e) {
      $("testHint").hidden = false;
      $("testHint").textContent = `Could not load the test: ${e}`;
    }
  }

  async function startTest() {
    setTestState("starting");
    setMsg($("testMsg"));
    try {
      await invoke("start_model_test");
    } catch (e) {
      setTestState("idle");
      setMsg($("testMsg"), String(e), "err");
      return;
    }
    // The user left the panel while the microphone was starting.
    if (testState !== "starting") {
      invoke("cancel_model_test").catch(() => {});
      return;
    }
    setTestState("reading");
    const started = Date.now();
    const tick = () => {
      const secs = Math.floor((Date.now() - started) / 1000);
      if (secs >= MAX_READING_SECS) finishTest();
      else setMsg($("testMsg"), `Recording… ${count(secs, "second")}. Read the text aloud, then click Done.`);
    };
    tick();
    timer = setInterval(tick, 250);
  }

  async function finishTest() {
    setTestState("testing");
    setMsg($("testMsg"), "Testing… this can take up to a minute");
    try {
      renderTest(await invoke("finish_model_test", { passage: $("testPassage").value }));
      setMsg($("testMsg"));
    } catch (e) {
      setMsg($("testMsg"), String(e), "err");
    }
    setTestState("idle");
  }

  function cancelTest() {
    if (testState !== "starting" && testState !== "reading") return;
    setTestState("idle");
    setMsg($("testMsg"));
    invoke("cancel_model_test").catch((e) => setMsg($("testMsg"), String(e), "err"));
  }

  // ---- Events ----

  const isOpen = () => $("panel-statistics").classList.contains("active");

  function loadPanel() {
    loadStats();
    loadTest();
  }

  for (const button of document.querySelectorAll(".nav-btn")) {
    button.addEventListener("click", button.id === "nav-statistics" ? loadPanel : cancelTest);
  }
  addEventListener("focus", () => isOpen() && loadPanel());
  addEventListener("pagehide", cancelTest);

  $("statDays").addEventListener("change", loadStats);
  $("testPassage").addEventListener("change", showPassage);
  $("testStart").addEventListener("click", () => (testState === "reading" ? finishTest() : startTest()));
  $("testCancel").addEventListener("click", cancelTest);
  $("statClear").addEventListener("click", async () => {
    if (!(await DF.confirm("Delete all statistics? This cannot be undone.", "Delete"))) return;
    try {
      await invoke("clear_stats");
      setMsg($("statClearMsg"), "Statistics deleted.", "ok");
    } catch (e) {
      setMsg($("statClearMsg"), `Could not delete the statistics: ${e}`, "err");
    }
    loadPanel();
  });

  if (isOpen()) loadPanel();
})();
