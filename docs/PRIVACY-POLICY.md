# DictaFlow Privacy Policy

**Last updated:** December 26, 2026

Invisionnaire ("we", "us") built DictaFlow as a local-first dictation app for macOS, Windows and Linux. This policy explains what data the app handles and how.

## Summary

- **Local transcription (default):** Your voice is processed on your computer. Audio is not sent to our servers.
- **Optional cloud transcription:** If you enable Groq or OpenAI in Settings, audio is sent to that provider using your API key. We do not receive that audio.
- **Update checks:** The app asks our server whether there is a new version. You can turn this off.
- **No account required:** DictaFlow does not require login to Invisionnaire or any third-party service for local use.

## Data stored on your device

DictaFlow may store the following in `~/Library/Application Support/DictaFlow/`:

| Data | Purpose |
|------|---------|
| Settings (hotkey, HUD, language mode) | Your preferences |
| Whisper model (~1.5 GB) | Offline speech recognition |
| Vocabulary | Words and corrections you add, and words learned from your fixes |
| Dictation history | Past transcriptions (local search), up to the last 500 |
| Recordings | Audio of dictations that failed to transcribe, kept so you can retry them, or of every dictation if you turn that on in Settings (`recordings/`). Deleted with the history entry |
| Cloud API key | Stored when you use Groq/OpenAI: in the Keychain on macOS, in the app's settings file on Windows and Linux |

We do not sync this data to Invisionnaire servers.

## Microphone and accessibility

DictaFlow requests:

- **Microphone** — to record speech while you hold the dictation hotkey.
- **Accessibility** — to paste transcribed text at your cursor, and to learn the words you fix afterwards (see below).

These permissions are used only for dictation functionality.

## Learning from your fixes

On a Mac, after pasting a dictation, DictaFlow reads that text box for up to a minute, to see whether you correct a misheard name or term. It stops sooner if you send the text, switch apps or start another dictation. Password fields and terminals are never read this way.

It compares the text on your computer and saves only the word: what was heard, and how you spelled it. It never saves or logs the text around it. You can see and remove learned words, or turn this off, in Settings under Vocabulary.

## Optional cloud backends

When you choose Groq or OpenAI transcription:

- Audio is encoded and sent directly to that provider's API, along with your vocabulary and learned words as spelling hints.
- Your API key is stored locally (Keychain on macOS, the settings file on Windows and Linux).
- Provider privacy policies apply: [Groq](https://groq.com/privacy-policy/), [OpenAI](https://openai.com/policies/privacy-policy/).

## Optional Ollama cleanup

If Ollama is installed and configured, dictated text may be sent to your local Ollama instance for cleanup. This stays on your machine unless you configure Ollama otherwise.

## Checking for updates

DictaFlow asks our server (`storage.bml.gg`) whether there is a new version, shortly after it starts and every four hours. The request contains no dictations, no settings and nothing that identifies you or your computer. As with any website, the server, and Cloudflare in front of it, can see your IP address.

An update is downloaded only when you choose to install it. You can turn the automatic check off in Settings; DictaFlow then only looks when you choose "Check for Updates".

## Analytics and tracking

DictaFlow does not include analytics, advertising, or third-party tracking SDKs.

## Children's privacy

DictaFlow is not directed at children under 13.

## Changes

We may update this policy. The "Last updated" date will change when we do.

## Contact

Questions: [GitHub Issues](https://github.com/Invisionnaire-LLC/DictaFlow/issues) or arosario@invisionnaire.com
