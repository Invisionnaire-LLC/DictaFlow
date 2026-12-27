    const body = document.body;
    const previewEl = document.getElementById('preview');
    const previewTextEl = previewEl.querySelector('span');
    const downloadLabelEl = document.getElementById('download-label');
    const bars = document.querySelectorAll('.bar');

    function setPreview(text) {
      const trimmed = String(text || '').trim();
      if (!trimmed) {
        previewTextEl.textContent = 'Listening…';
        previewEl.classList.add('empty');
        previewEl.scrollLeft = 0;
        return;
      }
      previewTextEl.textContent = trimmed;
      previewEl.classList.remove('empty');
      requestAnimationFrame(() => {
        previewEl.scrollLeft = previewEl.scrollWidth;
      });
    }

    // The status label shows model-download progress and short notices.
    let statusTimer = null;
    function clearStatus() {
      clearTimeout(statusTimer);
      statusTimer = null;
      body.dataset.notice = '';
      body.dataset.downloading = '';
      downloadLabelEl.textContent = '';
    }

    // 2500 ms matches HUD_NOTICE_DURATION in main.rs.
    function flashStatus(text, ms = 2500, kind = 'on') {
      clearTimeout(statusTimer);
      body.dataset.notice = kind;
      body.dataset.downloading = 'on';
      downloadLabelEl.textContent = text;
      statusTimer = setTimeout(clearStatus, ms);
    }

    function setDownloadProgress(pct) {
      const value = Math.max(0, Math.min(100, Number(pct) || 0));
      if (value <= 0) {
        body.dataset.downloading = '';
        downloadLabelEl.textContent = '';
        return;
      }
      body.dataset.layout = 'expanded';
      if (value >= 100) {
        flashStatus('Ready', 1800);
        return;
      }
      body.dataset.downloading = 'on';
      downloadLabelEl.textContent = `DL ${value}%`;
    }

    // The waveform is what the microphone hears. The middle bars show the sound right now,
    // and each pair further out shows a moment earlier, so a word starts in the middle and
    // spreads. Without sound the bars lie flat.
    const BAR_BASE = 4;
    const BAR_GROWTH = 24;
    // Loudness in decibels, like ears work: speech is only 2 to 10% of the full volume.
    // Quieter than QUIET_DB is background noise.
    const QUIET_DB = -46;
    const LOUD_DB = -20;
    const MOMENT_MS = 45;
    const MIDDLE = (bars.length - 1) / 2;
    const heights = new Array(bars.length).fill(0);
    const heard = []; // newest first: { at, level }
    let loudest = LOUD_DB;
    let barsRaf = null;

    /** How full a bar is for a sound level, 0 to 1. Louder microphones and voices move the top up. */
    function barLevel(rms) {
      const db = 20 * Math.log10(Math.max(rms, 1e-5));
      loudest = Math.max(db, LOUD_DB, loudest - 0.1);
      return Math.min(1, Math.max(0, (db - QUIET_DB) / (loudest - QUIET_DB)));
    }

    function hear(rms) {
      // A reading that arrives after the recording must not show up in the next one.
      if (barsRaf === null) return;
      heard.unshift({ at: performance.now(), level: barLevel(rms) });
      heard.length = Math.min(heard.length, 32);
    }

    // The frame loop runs only while recording, and only while the HUD is visible.
    function animateBars() {
      const now = performance.now();
      bars.forEach((bar, i) => {
        const time = now - Math.abs(i - MIDDLE) * MOMENT_MS;
        const level = heard.find((sound) => sound.at <= time)?.level ?? 0;
        // Up fast, down softer.
        heights[i] += (level - heights[i]) * (level > heights[i] ? 0.6 : 0.25);
        bar.style.height = (BAR_BASE + heights[i] * BAR_GROWTH).toFixed(1) + 'px';
      });
      barsRaf = requestAnimationFrame(animateBars);
    }
    function syncBars() {
      const run = body.dataset.state === 'recording' && !document.hidden;
      if (run && barsRaf === null) {
        animateBars();
      } else if (!run && barsRaf !== null) {
        cancelAnimationFrame(barsRaf);
        barsRaf = null;
        heard.length = 0;
        heights.fill(0);
        loudest = LOUD_DB;
        bars.forEach((bar) => { bar.style.height = ''; });
      }
    }
    document.addEventListener('visibilitychange', syncBars);

    function setLiveTranscript(enabled) {
      body.dataset.liveTranscript = enabled ? 'on' : 'off';
      if (!enabled) {
        previewTextEl.textContent = '';
        previewEl.classList.add('empty');
        previewEl.scrollLeft = 0;
      }
    }

    function applyHudLayout(expanded) {
      const transcriptOn = body.dataset.liveTranscript === 'on';
      const style = body.dataset.style;
      const shouldLayout = style === 'notch' || ((style === 'classic' || style === 'cursor') && transcriptOn);
      if (!shouldLayout) return;
      body.dataset.layout = expanded ? 'expanded' : 'compact';
      if (expanded && transcriptOn) {
        previewTextEl.textContent = 'Listening…';
        previewEl.classList.add('empty');
        previewEl.scrollLeft = 0;
      } else if (!expanded) {
        previewTextEl.textContent = '';
        previewEl.classList.add('empty');
        previewEl.scrollLeft = 0;
      }
    }

    (async () => {
      const tauri = await DF.tauri();
      if (!tauri) return;
      const { listen } = tauri.event;
      const { invoke } = tauri.core;
      await listen('state', (e) => {
        body.dataset.state = String(e.payload);
        // A new recording takes over the pill from a notice still on screen.
        if (e.payload === 'recording' && statusTimer !== null) clearStatus();
        syncBars();
      });
      await listen('rms', (e) => hear(Number(e.payload) || 0));
      await listen('hud_layout', (e) => {
        applyHudLayout(e.payload === 'expanded');
      });
      await listen('partial', (e) => {
        if (body.dataset.liveTranscript !== 'on') return;
        setPreview(e.payload);
      });
      await listen('live_transcript', (e) => {
        setLiveTranscript(Boolean(e.payload));
      });
      await listen('hud_style', (e) => {
        const style = String(e.payload);
        body.dataset.style = style === 'classic' || style === 'cursor' ? style : 'notch';
      });
      await listen('notice', (e) => flashStatus(String(e.payload)));
      // 6000 ms matches HUD_LEARNED_DURATION in main.rs.
      await listen('learned', (e) => flashStatus(`Learned ${e.payload}`, 6000, 'learned'));
      document.getElementById('undo').addEventListener('click', () => invoke('undo_learned'));
      await listen('model_download_progress', (e) => setDownloadProgress(e.payload));
      await listen('model_download_complete', () => setDownloadProgress(100));
      await listen('model_download_failed', () => {
        clearStatus();
        downloadLabelEl.textContent = 'DL failed';
        body.dataset.downloading = 'on';
      });
      try {
        body.dataset.style = await invoke('get_hud_style');
        setLiveTranscript(await invoke('get_live_transcript'));
      } catch (_) {}
    })();
