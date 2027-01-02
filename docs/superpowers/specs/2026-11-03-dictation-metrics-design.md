# Dictation metrics / Report panel — design

> **Not built this way.** Settings → Statistics replaced this plan on 2026-12-27: see
> [DECISIONS.md](../../../DECISIONS.md), "Statistics".

## Intent

Add a new **Report** section to the DictaFlow Settings window that surfaces
how well the dictation pipeline is actually serving the user. Three metrics
per transcription session, tracked over time:

1. **Dictation accuracy** — how much the user had to edit what was pasted.
2. **Speaking rate** — how many words per second (and per minute) they
   were dictating.
3. **Transcription latency** — how long it took from the moment they
   stopped recording to the moment text was in the field.

### Why

Right now the pipeline measures all of this in `tracing` log lines but
throws it away. There is no feedback loop telling the user whether a
particular model / cleanup setup / microphone / environment is working
for them, and no way to notice regressions when settings change. The
Report is that feedback loop.

## Goals

- One session row per completed transcription, with the three metrics,
  the target app, the model used, and timestamp.
- A lifetime / rolling summary at the top of the panel (median + mean
  per metric, trend arrow vs the previous window).
- A scrollable table of recent sessions below the summary.
- Data stored locally on disk; no network.
- Fail gracefully when accuracy can't be measured — show "n/a" and a
  short reason, don't drop the session from the list.

## Non-goals

- No cloud sync, no analytics upload, no account.
- No learned-words / personal-dictionary feature. (Wispr does this; it's
  out of scope here. If we want it later it's a separate project.)
- No per-word accuracy heatmap or hard-case surfacing. Just the top-line
  numbers for now.
- No live chart in-panel. A simple numeric summary + table beats a chart
  for this volume of data.
- No metrics for failed transcriptions (nothing was pasted) — they get
  logged elsewhere, not here.

## Anti-goals

- **Don't let the accuracy metric nag the user.** It's informational,
  shown only in the Report panel. No notifications, no "your accuracy
  dropped" popups.
- **Don't miscount edits as corrections when the user is appending new
  thoughts at the end of the inserted range.** That makes the metric
  useless.
- **Don't keep a persistent AX observer attached to every app.** Only
  attach when a transcription has just been pasted, detach when the
  correction window closes.

## Constraints

- **Stack:** Tauri (Rust backend, HTML/JS frontend). Rust-side work goes
  in `src-tauri/src/`, UI work in `dist/`.
- **AX permission:** We already ask for and require it (paste path uses
  it). Accuracy reading uses the same grant.
- **Opaque fields:** Secure text fields, some Electron / web
  contenteditables, VS Code's editor pane, terminal emulators, etc.
  often return nothing readable via AX. Those sessions get
  `accuracy: n/a` with `reason: "field unreadable"`.
- **Persistence:** JSON file under `~/Library/Application Support/
  DictaFlow/`, following the same locking pattern as `history.json`.
- **Volume:** Cap stored sessions at the same 500-entry rolling window
  used by history. Lifetime stats are rolled up separately so capping
  doesn't erase them.

## The how — decided

### Metric definitions

**Accuracy** (per session):
- Baseline = the exact text that `paste::paste()` inserted. This is the
  cleaned transcript post-LLM-cleanup, not the raw Whisper output.
- Comparison point = the content of the inserted range when the
  "correction window" closes.
- Metric = `1 − levenshtein(baseline, final_in_range) / max(len(baseline), 1)`,
  clamped to [0, 1], shown as a percentage.
- Character-level edit distance, not word-level — captures the "swapped
  one letter" case that word-level WER misses.
- **In-range only:** the inserted range is identified by two anchors
  captured at paste time: the 32 chars of the field *immediately before*
  the insert, and the 32 chars *immediately after*. When the correction
  window closes, we locate those anchors in the current field text
  (first match of pre-anchor, then first match of post-anchor *after*
  pre-anchor) and the inserted range is everything between them. If
  either anchor can't be re-located, `accuracy_reason: "anchors_lost"`
  and the row is logged without a score. Where available we also
  capture `AXSelectedTextRange` at paste time as a secondary signal to
  disambiguate when the pre-anchor appears more than once.
- **Appends don't count:** if `final_in_range` begins with `baseline`
  as an exact prefix, we trim the trailing addition before computing
  distance. (Equivalent for inserts at the start — if it ends with
  `baseline`, trim the leading addition.) Edits anywhere inside the
  inserted span count normally.

**Speaking rate** (per session):
- `words_in_transcript / recording_duration_secs`, reported as both
  WPS and WPM. `words_in_transcript` = whitespace-split tokens in the
  cleaned transcript. `recording_duration_secs` = audio captured.
- Silence counts in v1. We can add a VAD-based "speech only" variant
  later; not now.
- **Non-whitespace languages (CJK, Thai, etc.):** whitespace-split word
  count misleads for scripts that don't separate words. Detection:
  if `whitespace_tokens < max(1, chars / 10)` *and* `chars >= 20`, we
  treat the transcript as non-whitespace and omit WPS/WPM for the
  session (`wpm: null`, `wps: null`, `wpm_reason: "non_whitespace_lang"`).
  The row still records accuracy and latency.

**Transcription latency** (per session):
- `paste_done_at − recording_stopped_at`, in milliseconds. Measures
  *perceived* latency — the moment text first appears to the user —
  not when internal verify/sleep calls return.
- `recording_stopped_at` = the hotkey release / tap-toggle that ends
  capture.
- `paste_done_at`:
  - AX-insert path: immediately after `AXUIElementSetAttributeValue`
    returns success, *before* the 80 ms verify sleep.
  - Pasteboard ⌘V path: immediately after the CGEvent dispatch
    returns, *before* the 250 ms post-paste sleep.
  - These are captured with `Instant::now()` inside `paste.rs` and
    returned to the caller as part of a richer paste result (see
    "Session inclusion rules" below).

### Session inclusion rules

`paste::paste()` currently returns `Ok(())` for three visibly different
outcomes. We refactor it to return a richer result so `pipeline.rs` can
tell them apart, and the Report treats each as follows:

| Paste outcome | Session row | Accuracy | Reason (if n/a) |
|---|---|---|---|
| `Confirmed` (AX insert + verify) | yes | measured | — |
| `Unverified` (⌘V, text landed but field unreadable) | yes | n/a | `paste_unverified` |
| `TypedFallback` (keystrokes, field unreadable) | yes | n/a | `paste_typed_fallback` |
| `Failed` (text left on clipboard for manual paste) | no | — | — |

Accuracy-observable means: the target PID exposes a focused AX element
whose `AXValue` we could read right after paste. The `Unverified` /
`TypedFallback` sessions still record WPS/WPM and latency, so they
still count in the summary tiles.

### Correction window

Opens the instant paste succeeds, for `Confirmed` sessions only.
Closes on the **first** of:

1. Focus leaves the text field (AX focused-UI-element-change
   notification on the app observer).
2. The user starts another DictaFlow recording.
3. 2 minutes of no AX value-changed notifications on the field.
4. DictaFlow is told to quit.

When the window closes, we read the inserted range once, compute the
accuracy number, write the session row, and detach the observer.

### Observer

- `AXObserverCreate` targeting the PID we already captured in
  `paste::capture_frontmost_pid()`.
- Subscribe to `kAXFocusedUIElementChangedNotification` on the app
  element and `kAXValueChangedNotification` on the inserted element.
- **Runloop:** the observer source is installed on a dedicated
  long-lived thread that owns its own `CFRunLoop`, not on Tauri's
  main runloop. Standard macOS AX pattern — the thread is created
  once at app launch (owned by `AppContext`), listens for
  "attach this observer" / "detach" messages over a channel, and
  runs `CFRunLoopRun()` inside. Shutdown via `CFRunLoopStop` on app
  exit.
- Handler callbacks marshal back onto the Tauri main thread via
  `main_thread::run_on_main` when they need to touch shared state;
  the field read itself (`AXUIElementCopyAttributeValue`) happens on
  the observer thread, since the AX calls are thread-safe and the
  main thread shouldn't block on them.
- One observer at a time. If a new paste happens while one is open,
  we close the old one (lock in whatever we have as "final") before
  opening the new one.
- **Element acquisition for non-AX-insert paths:** `Unverified` /
  `TypedFallback` sessions don't have the element in hand. We don't
  try to re-acquire it — those sessions skip the observer entirely
  and store `accuracy_reason` immediately.

### Storage

- New file `~/Library/Application Support/DictaFlow/metrics.json`.
- Shape:
  ```json
  {
    "sessions": [
      {
        "id": "uuid",
        "ended_at": "ISO-8601",
        "target_bundle_id": "com.apple.TextEdit",
        "model": "groq · whisper-large-v3-turbo",
        "recording_duration_ms": 4321,
        "transcript_word_count": 17,
        "wps": 3.93, "wpm": 236.0,
        "wpm_reason": null,
        "latency_ms": 820,
        "pasted_char_count": 92,
        "accuracy": 0.978,
        "accuracy_reason": null,
        "edits_char_count": 2
      }
    ],
    "evicted_rollup": {
      "sessions_counted": 734,
      "sessions_with_accuracy": 692,
      "sessions_with_wpm": 701,
      "sum_accuracy": 702.4,
      "sum_wpm": 148311.0,
      "sum_latency_ms": 689340
    }
  }
  ```
- `evicted_rollup` holds *only* sessions that have fallen off the end
  of the 500-entry rolling window. The user-facing lifetime stats
  (what the header tiles show) are **computed on the fly** as
  `evicted_rollup + sum(current sessions[])` — so the live 500 are
  always included and nothing is double-counted across restarts.
- Cap `sessions` at 500. When trimmed, the departing session's numeric
  contributions are added to `evicted_rollup` in the same write.
- `wpm_reason` carries the omission code (`"non_whitespace_lang"`,
  `"recording_too_short"`, etc.) when `wpm` is null. `accuracy_reason`
  carries its own codes — `"paste_unverified"`, `"paste_typed_fallback"`,
  `"anchors_lost"`, `"window_timed_out"`, `"focus_lost_immediately"`.
- `model` is formatted once at write time via
  `AppContext::active_model_label()` (new helper): `"whisper · large-v3-turbo (local)"`,
  `"groq · whisper-large-v3-turbo"`, `"openai · gpt-4o-mini-transcribe"`, etc.
  Format = `"{provider} · {model_id}"`, local backend adds
  `" (local)"`.
- Written through `fs_util::with_file_lock` + `write_atomic`, same as
  the other JSON stores.
- In-memory cache via `RwLock`, same pattern as `settings::CACHE`.

### Rust module layout

New `src-tauri/src/metrics.rs` module:
- `MetricsStore` with `append(session)`, `load()`, `lifetime()`,
  `recent(n)`.
- `SessionDraft` built up by `pipeline.rs` during a run; finalized and
  handed to `MetricsStore::append` when the correction window closes.
- `CorrectionWindow` struct owning the AX observer, the baseline, the
  anchor pair, and the close-reason.

### Pipeline integration points (`src-tauri/src/pipeline.rs`)

- On hotkey press: stamp `recording_started_at`.
- On hotkey release: stamp `recording_stopped_at`.
- After transcription: stamp `transcription_done_at`, capture
  `transcript`, `word_count`, `model_id`.
- After paste success: stamp `paste_done_at`, capture `pasted_text`,
  `pasted_range_anchors`, open the `CorrectionWindow` for
  `paste_target_pid`.
- `CorrectionWindow` closure writes the session row.

### UI (`dist/settings.html`, `dist/settings.js`)

- New sidebar button `data-panel="report"`, placed between "Vocabulary"
  and "Startup".
- New `<section id="panel-report">` with:
  - **Header strip** of four tiles: Accuracy, WPM, Latency, Sessions.
    Each shows the lifetime mean and an arrow comparing this week to
    the previous week.
  - **"Recent sessions" table**, 20 rows, columns: time, app, model,
    accuracy (with reason tooltip if n/a), WPM, latency.
  - **"Export…"** button that writes a CSV of all stored sessions to
    `~/Downloads/dictaflow-metrics-{yyyyMMdd-HHmmss}.csv` and then
    reveals the file in Finder. No new Tauri dialog plugin
    dependency; path is fixed and surfaced via the existing Finder
    reveal path.
- Panel is lazy-loaded the first time its button is clicked (same
  pattern as the existing `loadVocabularyPanel` in `settings.js`).
- Data fetched via two new Tauri commands:
  `metrics_lifetime` → the `lifetime` block + per-window deltas, and
  `metrics_recent(limit)` → the most recent N session rows.
- One more command, `metrics_export_csv(path)`, for the Export button.

## What's left to the builder

- Exact label wording on the four header tiles (short, sentence-case).
- Whether to render the trend arrow as ↑ / ↓ / → with a colored
  percentage, or as a tiny sparkline. Pick one and go; we can revisit.
- The CSV column order and header names for the export.
- Threshold for how small a session must be before it's excluded from
  the WPM average (e.g. a 0.4-second blurt distorts things). Pick a
  sensible floor like 2s and document it in the module.
- The "n/a reason" copy strings shown in the table.
- Whether the panel refreshes automatically when the window is focused,
  or only on open. (Automatic on focus is nicer; cheap to do with
  Tauri's window events.)
- Any additional AX notifications beyond `focused-UI-element-changed`
  and `value-changed` that the builder finds necessary for the specific
  element types we hit in practice.
