# DictaFlow

DictaFlow is a dictation app for Mac, Windows and Linux that lives in your menu
bar or tray. Hold **Option+Space** (**Alt+Space** on Windows and Linux, or
any hotkey you pick), say what you want to write, and release. It transcribes
what you said with Whisper, fixes the punctuation, drops the "um"s and "uh"s, and
pastes the text wherever your cursor is: Notes, Slack, a browser, your editor, a
terminal.

Everything runs on your computer by default. Your voice never leaves it unless
you choose a cloud backend in Settings.

## What's in here

| Part | What it is |
|------|------------|
| **The app** (`src-tauri`) | A [Tauri](https://tauri.app) app written in Rust: the hotkey, the microphone, Whisper, the cleanup and the paste. |
| **The windows** (`dist`) | Plain HTML and JavaScript, no framework: the floating HUD, Settings, History and About. |
| **Release tooling** (`scripts`) | Building, signing and releasing for each platform. |

## What it does

### Talk anywhere you can type

- **Hold to talk.** Hold the hotkey while you speak and let go when you're
  done.
- **Or tap to toggle.** A quick tap starts recording and the next tap stops
  it, for longer thoughts.
- **It pastes where you were.** DictaFlow remembers which app was in front
  when you started and pastes there, even if you clicked away. On Windows and
  Linux, if another window is in front by then, it copies the text instead and
  says so.
- **Auto-send** (optional) presses Enter right after pasting, for chat apps. It
  doesn't when the text didn't go in or another app is in front.

### A small HUD that shows what's happening

A pill floats on screen while you dictate: a blue mic while it listens, an
amber spinner while it thinks, red if something went wrong. Pick one of three
styles under **Settings → Appearance**:

- **Notch**: a slim bar at the top of the screen.
- **Classic**: a pill near the bottom, with a live waveform. Drag it anywhere.
- **Cursor** (on a Mac): follows your mouse, across monitors.

With **live transcript** on, the HUD shows the words as you say them.

### Cleanup that stays out of the way

Every dictation goes through two passes:

1. **Rules**, which are instant and always on: they remove fillers ("um",
   "uh"), collapse stutters ("the the", but not "very very"), capitalize
   sentences, add the final period, and turn spoken commands into punctuation
   ("new line", "new paragraph", "question mark", and "period" or "comma" when
   you clearly mean them, so "the new line of shoes" stays as it is).
2. **A local LLM** (optional): [Ollama](https://ollama.com) with `gemma3:1b`
   by default, or [LM Studio](https://lmstudio.ai), polishes the phrasing.
   It gets 800 ms. If it's not running, too slow, or returns nothing, you get
   the rules version. You always get text back.

### Your words, spelled your way

Under **Settings → Vocabulary**:

- **Words to recognize**: names and terms Whisper should expect (`McKenzie,
  Anthropic, CUDA`). They bias transcription before you speak.
- **Corrections**: "heard → wanted" pairs (`use cloud` → `use Claude`),
  applied to every dictation. Their "wanted" side also goes into Whisper's
  hint list.
- **Learned words** (on a Mac): fix a misheard name or term right after
  dictating, and DictaFlow remembers your spelling. Fix it the same way twice
  and it gets replaced for you. The pill shows what was learned, with an
  **Undo** button. Fixing the text in History teaches it too. Only the word is
  saved, on your Mac, and you can turn it off.

### Languages

Auto-detect and keep whatever language you speak, force English or Spanish,
or **translate** anything you say into English (with Groq or OpenAI; the
local model can't translate). Switch from the menu bar or Settings.

### History

**History…** in the menu lists your last 500 dictations: search them, fix the
text, copy the cleaned or raw version, or delete them. In Settings you can have
dictations expire after 30 days, 7 days or 1 day, or turn History off.

### Statistics

**Settings → Statistics** shows how long your text takes to appear and where
that time goes, how often you had to fix a word, and what went wrong, for each
speech model and microphone. **Test the models** compares the models directly:
read a short text aloud once, and each one shows its mistakes and its speed.
Only numbers are saved, for 90 days, on your computer.

## How it works

```
Hotkey down ──▶ microphone (cpal) ──▶ every 350 ms: last 2 s ──▶ Whisper ──▶ HUD live text
     │
Hotkey up
     │
     ▼
16 kHz mono, DC removed, 80 Hz high-pass, silence trimmed
     │
     ▼
Whisper large-v3-turbo on your GPU   or   Groq / OpenAI, if you chose them
     │
     ▼
Rules ──▶ your corrections ──▶ Ollama / LM Studio (800 ms, optional)
     │
     ▼
Paste at the cursor ──▶ saved to History
```

- **Transcription** runs [whisper.cpp](https://github.com/ggerganov/whisper.cpp)
  through `whisper-rs`, with a compact `large-v3-turbo` model (874 MB). It
  downloads once on first launch; the HUD shows the progress. The full-size
  model (1.6 GB) is in Settings → Models.
- **Live preview** only ever transcribes the last couple of seconds, so it
  costs the same at second 50 as at second 5, and it stops the moment you
  release the key so the final transcription never waits behind it.
- **Pasting** uses the clipboard and ⌘V. It checks whether the text actually
  landed, and only then puts your old clipboard back. If the text clearly
  didn't land, it types it instead. Terminals only ever get ⌘V, since they
  can't be checked and typing as well could enter the text twice.
- **The clipboard stays private.** Dictations are marked so that clipboard
  managers and your other devices skip them, and one that's left there for you
  to paste is cleared after five minutes.
- **One dictation** can be up to 60 seconds long; at 60 seconds it finishes
  on its own and pastes what you said.
- **No account, no analytics, no tracking.** The only network calls are the
  model download from Hugging Face, the check for new versions (which you can
  turn off) and the online services you choose: Groq or OpenAI, or AI cleanup
  that runs on another computer. Settings asks before it uses that. See the
  [privacy policy](docs/PRIVACY-POLICY.md).

### Updates

DictaFlow looks for a new version when it starts and every four hours. When there is one, a small window shows what changed, without taking
focus from what you're doing. Nothing is downloaded until you click **Install
and Restart**, every update must carry our signature, and a dictation is never
interrupted.

You can also use **Check for Updates…** in the DictaFlow menu, or turn the automatic
check off under **Settings → Startup**.

### Cloud transcription (optional)

Prefer speed over offline? Pick **Groq** or **OpenAI** under **Settings →
Models** and paste your API key. On a Mac the key goes into the
Keychain, and the app's windows only ever see a masked hint (`gsk_…Ez77`).
Audio is then sent to that provider on each dictation, and the local Whisper
model is unloaded to free memory.

## Get started

| | Works on | Download |
|---|---|---|
| Mac | Apple silicon, macOS 12 or later | [DictaFlow-arm64.dmg](https://storage.bml.gg/dictaflow-releases/DictaFlow-arm64.dmg) |
| Windows | Windows 10 or 11, 64-bit | [DictaFlow-Setup.exe](https://storage.bml.gg/dictaflow-releases/DictaFlow-Setup.exe) |
| Linux | 64-bit, Ubuntu 24.04 or as recent | [DictaFlow.AppImage](https://storage.bml.gg/dictaflow-releases/DictaFlow.AppImage) |

New versions install from inside the app.

- **Mac:** open the file, drag DictaFlow to Applications, and continue with step 2 below.
- **Windows:** if SmartScreen asks, choose **More info**, then **Run anyway**.
- **Linux:** make the file executable (`chmod +x DictaFlow.AppImage`) and run it. It needs
  FUSE 2 (`libfuse2t64` on Ubuntu 24.04). On Wayland, see [LINUX.md](LINUX.md) for the hotkey
  and pasting.
- **Graphics:** on Windows and Linux, Whisper runs on any graphics card with a Vulkan driver
  (NVIDIA, AMD or Intel). Without one, pick Groq or OpenAI under **Settings → Models**, because
  the local model is slow on a processor alone.

To build it yourself, you need:

- A Mac with Apple silicon. For Windows and Linux, see below.
- [Rust](https://rustup.rs) (stable), [CMake](https://cmake.org) and the Xcode
  Command Line Tools (`xcode-select --install`).
- Optional: [Ollama](https://ollama.com) or [LM Studio](https://lmstudio.ai)
  for the LLM cleanup pass.

**1. Build and run it:**

```bash
git clone https://github.com/Invisionnaire-LLC/DictaFlow.git
cd DictaFlow/src-tauri
cargo run
```

The first launch downloads the Whisper model, which takes a few minutes.

**2. Grant two permissions** when macOS asks, or from **Settings →
Permissions**:

| Permission | Why |
|------------|-----|
| **Microphone** | To hear you. |
| **System & App Protection Override** | To paste at your cursor. Without it, the text is copied instead and the HUD says so. |

Before macOS 27.3 the second one is called **Device Control and Data Access**, and before macOS 27
**Accessibility**. From 27.3 you add DictaFlow with **+** and choose **Override System
Protections**. With **Choose Apps**, it only pastes into the apps you pick.

**3. (Optional) Turn on the LLM cleanup:**

```bash
ollama pull gemma3:1b
```

DictaFlow finds Ollama on its own. For LM Studio, pick it under **Settings →
Models** and set its server address.

<details>
<summary><b>Install it as a real app</b> in /Applications</summary>

```bash
./scripts/install-macos.sh
```

This builds `DictaFlow.app`, signs it with the best certificate in your
keychain (Developer ID, then Apple Development, then ad-hoc), and installs it.

> [!NOTE]
> macOS ties the Accessibility permission to the app's signature. With
> ad-hoc or Apple Development signing, every rebuild can silently revoke it:
> the HUD shows the text was copied instead of pasted. Re-grant it under
> **Settings → Permissions**. A Developer ID certificate makes the grant
> survive rebuilds. [AGENTS.md](AGENTS.md) explains why and how to diagnose
> it.

</details>

<details>
<summary><b>Windows and Linux</b></summary>

Both build from the same code, with Whisper on Vulkan:

- **Windows**: see [docs/BUILD-WINDOWS.md](docs/BUILD-WINDOWS.md).
- **Linux**: see [LINUX.md](LINUX.md), including Wayland, where global
  hotkeys depend on the compositor and you can bind a toggle command to a key
  instead.

</details>

### Where your data lives

Everything is in one folder: settings, history, your vocabulary and
corrections, statistics, the Whisper model, and any recordings. Audio is kept only for
dictations that failed, so you can retry them from History, unless you turn on
**Keep the audio of every dictation** in Settings. It's deleted along with its
History entry, or when you turn that off. The log never has your text in it and
stays under 1 MB.

| | Data | Log |
|---|---|---|
| macOS | `~/Library/Application Support/DictaFlow` | `~/Library/Logs/DictaFlow/app.log` |
| Windows | `%LOCALAPPDATA%\DictaFlow` | `%LOCALAPPDATA%\DictaFlow\logs\app.log` |
| Linux | `~/.local/share/DictaFlow` | `~/.local/share/DictaFlow/logs/app.log` |

**Clear all** in History deletes every dictation, its audio, the statistics and
the log. To delete everything when you uninstall, tick **Delete the application
data** on Windows, or delete the folders above on a Mac or Linux.

## Development

In `src-tauri`:

| Command | What it does |
|---------|--------------|
| `cargo run` | Runs DictaFlow from the repo. |
| `cargo test` | The unit tests: audio DSP, cleanup rules, dictionary, paste checks, history, statistics, settings. |
| `cargo clippy --all-targets -- -D warnings` | The lint, along with `cargo fmt --check`. Both must pass before a commit. |
| `cargo tauri build --bundles app` | Builds `DictaFlow.app` (needs `cargo install tauri-cli --version "^2.0"`). |
| `../scripts/release-macos.sh` | A signed (and, with Developer ID, notarized) release build. |
| `../scripts/release.sh --test-build` | The build a release would use, tested and started once. Publishes nothing. |
| `../scripts/release.sh 1.2.3 --notes "- What changed"` | Publishes a version, which installed apps then offer. |

Release scripts read their Apple credentials from `scripts/apple-release.env`,
which is gitignored: copy
[`scripts/apple-release.env.example`](scripts/apple-release.env.example) and
fill it in.

```
src-tauri/src/   main.rs (tray, HUD, Settings commands), pipeline.rs (hotkey →
                 record → transcribe → clean → paste), audio.rs, asr.rs (Whisper),
                 cloud_asr.rs (Groq/OpenAI), cleanup/ (rules, Ollama, LM Studio),
                 paste.rs, accessibility.rs, dictionary.rs, history.rs, settings.rs, secrets.rs,
                 stats.rs, model_test.rs, updater.rs
dist/            the HUD, Settings, History, Update and About windows; common.js
scripts/         signing, notarization and release tooling
docs/            privacy policy, Windows build notes
```

[AGENTS.md](AGENTS.md) (in Spanish) is the guide for working on the code:
macOS signing and permissions pitfalls, settings format, and project rules.

## What's next

- **Real testing on Windows and Linux.**
- **Longer dictations** than 60 seconds.

## License

DictaFlow is free software under the [GNU General Public License v3](LICENSE),
with one added term in [NOTICE](NOTICE): fork it, change it and share it, as
long as your version stays open source under the same license and keeps the
credit "DictaFlow by Invisionnaire LLC" with a link back here, in its About
screen and its README.

## Support DictaFlow

DictaFlow is free and made in spare time. If it saves you some typing, you
can buy me a coffee:

[![Support me on Ko-fi](https://img.shields.io/badge/Ko--fi-Buy%20me%20a%20coffee-FF5E5B?logo=ko-fi&logoColor=white)](https://ko-fi.com/adrianrosariopr)
