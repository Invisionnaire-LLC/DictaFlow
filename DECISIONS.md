# DictaFlow decisions

Why DictaFlow works the way it does, newest first. Read this before changing one of these
behaviors, and add an entry whenever a choice is made that someone could reasonably question later.

**By** says who made the call. "Default" means it was picked as the cautious option while doing the
work and hasn't been reviewed yet, so it's the easiest kind to change.

## 2026-12-24

### Speech and live preview

**Previews use a shorter Whisper window (512, not 256).** 512 makes a preview pass much faster with
nearly the same text. 256 got words wrong and turned Spanish into English. The final text always
uses the full window. *By: default.*

**In Auto, the final pass reuses the language the previews detected**, but only when at least two
previews found one and none disagreed. It saves about 200 ms. Retrying from History detects the
language again. *By: default.*

**The silence threshold stays at 0.01.** Recordings of a second or more with no speech now say "No
speech heard", and the log records how loud they were. Change the threshold once those logs show it
is wrong. *By: default.*

**The speech model is pinned to one exact file** and checked by SHA-256 while downloading. It isn't
checked at every launch, because hashing 1.5 GB is slow. A failed download starts over instead of
resuming, and gives up after 30 seconds of silence from the server. *By: default.*

**Translate is offered only with Groq or OpenAI.** OpenAI didn't train the local model
(large-v3-turbo) to translate, so it returns the original language. With the local engine, a saved
Translate setting acts as Auto. Groq and OpenAI each translate with only one of their models, so
that one is used whichever is selected. *By: Adrian.*

### AI cleanup

**A reply that is cut off, or changes the text too much, is thrown away** and the rules output is
used. Losing the polish is better than losing words. *By: Adrian, as part of the P0 fixes.*

**DictaFlow never switches cleanup models on its own.** If the chosen one fails, Settings says why
and the pill says "AI cleanup off" once, until it works again. A single slow or rejected reply only
shows in Settings. *By: default.*

### Recordings and data

**Voice recordings are off by default.** Audio is kept only for failed dictations, so they can be
retried from History. Settings can keep all of it. *By: Adrian, as part of the P0 fixes.*

**Data files are readable only by the user**, and a damaged file is backed up before it is replaced.
A file that can't be read is never overwritten. *By: default.*

### Hotkey, clipboard and quitting

**If the hotkey can't be registered, the app still opens.** It keeps the saved hotkey and opens
Settings with an explanation, instead of picking another one. *By: default.*

**The old clipboard comes back only after a confirmed paste**, with images, files and formatting.
Otherwise the transcript stays there to paste by hand. Anything copied during the paste is kept.
Over 256 MB or 2 seconds, only the text is saved. *By: default.*

**On macOS the app exits without running C++ cleanup.** Whisper's cleanup crashes if a model is
loaded, and macOS frees the memory anyway. *By: default.*

**The control socket exists only on Linux.** On a Mac it let any program start the microphone.
*By: Adrian, as part of the P0 fixes.*

### Builds and security

**Library and Rust versions are pinned**, so a new release can't break the build overnight.
*By: Adrian.*

**Nothing runs on GitHub when code is pushed.** The macOS CI workflow is switched off there; its file
stays in case it's wanted again. Run the format check, clippy and tests locally before committing.
*By: Adrian.*

**The advisory check runs weekly**, or by hand, and never on a push. *By: default.*

**Tauri 2.13 was its own change**, tested apart from the bug fixes, because it replaces the window,
tray and web view code. Library updates must work with the pinned Rust version:
`CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo update -p <crate>` takes care of that.
*By: Adrian.*

**On Windows the pill can't take focus.** From Tauri 2.13, showing it would otherwise pull focus from
the app being dictated into. *By: default.*

**The installer deletes its build copy of the app** after installing, so Spotlight shows only one.
*By: Adrian.*

**Signing keys are imported for named tools only**, never with `-A`, which lets every app use them.
*By: default.*
