# Security Policy

## Reporting a vulnerability

Please **do not open a public issue** for security problems. Use GitHub's private reporting instead:
**Security → Report a vulnerability** on this repository. Include the version (Settings → About),
your OS, and steps to reproduce.

We aim to acknowledge reports within a few days and will credit you in the fix unless you'd rather
stay anonymous.

## Supported versions

Only the latest release receives security fixes.

## Security model

DictaFlow is a local-first dictation app. The things it is trusted with, and how it handles them:

| Area | How it's handled |
|---|---|
| **Audio & transcripts** | Processed on-device by default (Whisper). Stored only under the app's data folder. Audio is kept only for dictations that failed, unless you choose to keep all of it. Nothing is sent anywhere unless you pick a cloud backend, or a cleanup model or server that isn't on your computer. |
| **Cloud API keys** (Groq / OpenAI) | macOS Keychain; never logged and never sent to the webview (the UI only gets a masked hint like `gsk_…Ez77`). On Linux/Windows the key lives in `settings.json`. |
| **Network** | Cloud transcription goes over HTTPS straight from Rust (`reqwest`), never from the webview. The cleanup LLM is an Ollama or LM Studio server on this computer by default, and Settings asks before using one that isn't. Dictated text never goes through a web proxy unencrypted, and redirects are not followed. |
| **Clipboard** | Pasted dictations are marked as private for clipboard managers and history, and are not shared with your other devices. One left there for you to paste is cleared after five minutes (except on Wayland). |
| **Log** | No dictated text and no names of the apps you dictate into. At most 1 MB, readable only by you. |
| **Statistics** | Numbers only, for 90 days: no dictated text and no names of the apps you dictate into. Never sent anywhere. |
| **Webview** | Strict CSP (no remote scripts or connections) and minimal Tauri capabilities. Transcribed text is escaped or set as text, never injected as HTML. |
| **Other apps** | Accessibility (macOS) is used only to paste at the cursor, to read the focused field to confirm the paste, and to learn the words you fix there afterwards, which you can turn off. |
| **Telemetry** | None: no analytics, crash reporting, or tracking SDKs. |

See [docs/PRIVACY-POLICY.md](docs/PRIVACY-POLICY.md) for exactly what is stored on disk.
