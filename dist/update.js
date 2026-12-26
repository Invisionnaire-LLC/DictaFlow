(async () => {
  const tauri = await DF.tauri();
  if (!tauri) return;
  const { invoke } = tauri.core;
  const byId = (id) => document.getElementById(id);

  let version = "";
  let run = null;

  /** What the window shows in each state; anything left out is hidden. */
  const VIEWS = {
    idle: () => ({ title: "Checking for updates…" }),
    checking: () => ({ title: "Checking for updates…" }),
    current: () => ({ title: "DictaFlow is up to date", detail: `You have version ${version}.` }),
    available: (s) => ({
      title: `DictaFlow ${s.version} is available`,
      detail: `You have version ${version}. DictaFlow restarts to finish the update.`,
      notes: s.notes,
      close: "Later",
      action: "Install and Restart",
      command: "install_update",
    }),
    downloading: (s) => ({
      title: `Downloading DictaFlow ${s.version}…`,
      detail: "You can keep dictating. The update waits until you finish.",
      percent: s.percent,
    }),
    installing: (s) => ({ title: `Installing DictaFlow ${s.version}…` }),
    failed: (s) => ({
      title: s.can_install ? "The update didn't work" : "Couldn't check for updates",
      detail: s.message,
      action: "Try Again",
      command: s.can_install ? "install_update" : "check_for_updates",
    }),
  };

  function setText(id, text) {
    byId(id).textContent = text || "";
    byId(id).hidden = !text;
  }

  function show(status) {
    const view = VIEWS[status.state](status);
    setText("title", view.title);
    setText("detail", view.detail);
    setText("notes", view.notes);
    setText("action", view.action);
    byId("close").textContent = view.close || "Close";
    byId("progress").hidden = view.percent === undefined;
    byId("progress").value = view.percent || 0;
    run = view.command;
  }

  byId("action").addEventListener("click", () => run && invoke(run));
  byId("close").addEventListener("click", () => invoke("close_update"));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") invoke("close_update");
  });

  version = (await invoke("get_build_info")).version;
  await tauri.event.listen("update_status", (e) => show(e.payload));
  show(await invoke("get_update_status"));
})();
