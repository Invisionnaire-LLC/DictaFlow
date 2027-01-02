# DictaFlow Privacy Policy

**Last updated:** December 27, 2026

Invisionnaire ("we", "us") built DictaFlow as a local-first dictation app for macOS, Windows and Linux. This policy explains what data the app handles and how.

## Summary

- **Local transcription (default):** Your voice is processed on your computer. Audio is not sent to our servers.
- **Optional cloud transcription:** If you enable Groq or OpenAI in Settings, audio is sent to that provider using your API key. We do not receive that audio.
- **Optional AI cleanup:** Dictated text goes to Ollama or LM Studio on your computer. It leaves your computer only if you choose a model or server that runs somewhere else, and Settings tells you before you do.
- **Downloads:** The speech model is downloaded once from Hugging Face. The app also asks our server whether there is a new version, which you can turn off.
- **No account required:** DictaFlow does not require login to Invisionnaire or any third-party service for local use.

## Data stored on your device

DictaFlow keeps its data in one folder on your computer:

| | Data | Log |
|---|---|---|
| macOS | `~/Library/Application Support/DictaFlow` | `~/Library/Logs/DictaFlow` |
| Windows | `%LOCALAPPDATA%\DictaFlow` | `%LOCALAPPDATA%\DictaFlow\logs` |
| Linux | `~/.local/share/DictaFlow` | `~/.local/share/DictaFlow/logs` |

It may store the following:

| Data | Purpose |
|------|---------|
| Settings (hotkey, HUD, language mode) | Your preferences |
| Whisper model (874 MB, or 1.6 GB if you choose the full-size one) | Offline speech recognition |
| Vocabulary | Words and corrections you add, and words learned from your fixes |
| Dictation history | Past transcriptions (local search), up to the last 500 |
| Recordings | Audio of dictations that failed to transcribe, kept so you can retry them, or of every dictation if you turn that on in Settings (`recordings/`). Deleted with the history entry, or when you turn that off |
| Statistics | Numbers about each dictation of the last 90 days: when it was, how long each step took, how many words it had and how many you fixed, whether it worked, and the speech model and microphone used. It doesn't include what you said or which app you were using. The result of your last model test, in which you read a given text aloud, is kept too |
| Log | Technical events that help find problems: when you dictated, for how long, with which microphone, and what went wrong. It doesn't include what you said or which app you were using. Only the newest part is kept, up to 1 MB |
| Cloud API key | Stored when you use Groq/OpenAI: in the Keychain on macOS, in the app's settings file on Windows and Linux |

We do not sync this data to Invisionnaire servers.

### Deleting your data

- **Clear all** in History deletes every dictation, its audio, the statistics and the log. **Delete statistics** in Settings deletes only the statistics.
- **On Windows**, tick "Delete the application data" when you uninstall DictaFlow, and everything above is deleted with it.
- **On macOS and Linux**, quit DictaFlow and delete the folders above. On macOS, a saved API key is in Keychain Access under `com.invisionnaire.dictaflow`.

## Microphone and accessibility

DictaFlow requests:

- **Microphone** — to record speech while you dictate: for as long as you hold the hotkey or, after a quick tap, until you tap it again. A recording ends by itself after 60 seconds.
- **Accessibility** (macOS; called **Device Control and Data Access** in macOS 27.0 to 27.2 and **System & App Protection Override** from 27.3) — to paste transcribed text at your cursor, to check that it arrived, and to learn the words you fix afterwards (see below).

These permissions are used only for dictation functionality.

## Clipboard

When DictaFlow can't type a dictation straight into a text box, it copies it and pastes it for you. The copy is marked as private, which tells clipboard managers, clipboard history and clipboards shared between your devices, such as Apple's Universal Clipboard, to skip it.

On a Mac, what you had copied before comes back as soon as DictaFlow sees that the text arrived. Otherwise the dictation stays on the clipboard, so you can paste it yourself, and is cleared after five minutes. On Linux with Wayland it stays there until you copy something else.

## Learning from your fixes

On a Mac, after pasting a dictation, DictaFlow reads that text box for up to a minute, to see whether you correct a misheard name or term. It stops sooner if you send the text, switch apps or start another dictation. Password fields and terminals are never read this way.

It compares the text on your computer and saves only the word: what was heard, and how you spelled it. It never saves or logs the text around it. You can see and remove learned words, or turn this off, in Settings under Vocabulary.

## Optional cloud backends

When you choose Groq or OpenAI transcription:

- Audio is encoded and sent directly to that provider's API, along with your vocabulary and learned words as spelling hints.
- Your API key is stored locally (Keychain on macOS, the settings file on Windows and Linux).
- Provider privacy policies apply: [Groq](https://groq.com/privacy-policy/), [OpenAI](https://openai.com/policies/privacy-policy/).

## Optional AI cleanup

If Ollama or LM Studio is running, dictated text is sent to it to be cleaned up. With the default setup, this stays on your computer. The text leaves your computer only if you choose:

- an Ollama model that runs on Ollama's own servers ([Ollama's privacy policy](https://ollama.com/privacy)), or
- an LM Studio server on another computer.

Settings asks you before it uses either one, and shows a notice for as long as you do.

## Downloading the speech model

The first time it starts, DictaFlow downloads the Whisper speech model (874 MB, or 1.6 GB if you choose the full-size one) from [Hugging Face](https://huggingface.co/privacy). The request contains nothing about you or your dictations. As with any website, Hugging Face can see your IP address.

On a Windows PC without Microsoft's WebView2, the installer downloads it from Microsoft.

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
