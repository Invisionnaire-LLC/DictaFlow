# DictaFlow decisions

Why DictaFlow works the way it does, newest first. Read this before changing one of these
behaviors, and add an entry whenever a choice is made that someone could reasonably question later.

**By** says who made the call. "Default" means it was picked as the cautious option while doing the
work and hasn't been reviewed yet, so it's the easiest kind to change.

## 2026-12-24

### Updates and releases

**DictaFlow updates itself the way CodeForge does.** Installed apps read a small file on our own
storage server and offer what they find there. *By: Adrian.*

**It asks first.** Checking is automatic and can be turned off, but nothing is downloaded or installed
until the user clicks. The offer waits for a dictation to finish and never takes focus, because the
next dictation would otherwise be pasted into the wrong window. *By: default.*

**Every release is for Mac, Windows and Linux, and each goes out as soon as it works.** One that fails
never holds back the others: it is fixed and released on its own, under the same version. This replaced
"all three or none" after a Windows-only failure held back 1.0.2. Each platform has its own update file,
so one that is behind keeps the version it has. Each updates itself. On Linux that is only the AppImage,
the one Linux file we publish. *By: Adrian, 2026-12-26.*

**Windows uses Vulkan instead of CUDA.** It runs on NVIDIA, AMD and Intel cards instead of only NVIDIA,
needs no extra NVIDIA files, and can be built on our Linux machine. The installer brings its own Vulkan
loader, so the app also starts on a PC without a graphics driver. *By: default, 2026-12-26.*

**The Windows and Linux compilers live in one folder on the build machine**, a small Ubuntu of their
own, so they never touch what other apps build with there. *By: default, 2026-12-26.*

**Every update is signed with DictaFlow's own key**, kept outside the repository. An app refuses any
file that key didn't sign. If the key is lost, installed apps can't be updated any more and people have
to download the app again. *By: default.*

**GitHub gets the notes and a download link, not the files.** Those stay on our storage server, and
nothing is built on GitHub. *By: Adrian, from the release setup guide.*

### Learned words

**DictaFlow learns when the user fixes a word**, like Wispr Flow: automatically, with Undo in the pill,
and on by default. Only the word pair is saved, on this computer. *By: Adrian, from a proposal.*

**The first fix is a hint, the second a replacement.** One fix adds the word to Whisper's hints. The
same fix again replaces the word from then on, unless the misheard word is a normal one like "cloud",
which would break other sentences. *By: Adrian, from a proposal.*

**Only names and terms are learned**, not grammar, rewrites or likely typos. The spell checker in
macOS (English and Spanish) tells which words are normal. When in doubt, nothing is learned. *By:
default.*

**At most 50 learned words are kept**, and about 300 characters of them are used as hints, newest
first. Too many hints make Whisper less accurate. *By: default.*

**It looks at the text box instead of watching the keyboard.** It reads the box every 0.4 seconds for
up to a minute. Once the text is gone, as after sending, the last look counts. *By: default.*

### The pill

**Its position is set in points, not pixels.** With monitors of different scales, pixels were converted
with the scale of the monitor the pill was still on, so it stayed there. *By: default.*

**The waveform shows only what the microphone hears.** No animation of its own: the middle bars are the
sound right now, the outer ones a moment earlier, and silence is flat. Heights follow loudness in
decibels, because speech is only 2 to 10% of the full volume and a plain scale barely moved. *By: user,
2026-12-26.*

### Cleanup rules

**Only small words are treated as stutters** ("the the", "de de"). Other repeats are usually meant, as
in "very very good" or "had had". *By: default.*

**A spoken command inside a sentence stays as words.** After "the" or "a", or before "of", it isn't a
command: "the new line of shoes", "came to a full stop". *By: default.*

**Dictated measurements are written as fractions**: "7 3/8", not "7th and 3 8th" or "7 3 8ths", which
Whisper sometimes makes of them. Not before words like "graders" or "Street". *By: Adrian; the
exceptions by default, 2026-12-26.*

**Amounts get digits, other small numbers stay words.** Whisper spells out numbers up to about twelve, so
time, money, percentages, sizes and words like "step" get "1 hour", "$5", "10%" and "step 2". "One thing",
"two people" and "one second, please" read better as words. In Spanish "una hora" stays, because it is also
"an hour". *By: Adrian; the exceptions by default, 2026-12-26.*

### Speech and live preview

**The default speech model is a compressed version of the one we had**, 874 MB instead of 1.6 GB. On
100 recordings, half English and half Spanish, both got about 105 words wrong, and 99 came out the
same. It uses 40% less memory and takes about 10 ms longer. Settings still offers the full-size one,
and no downloaded model is ever deleted. *By: Adrian, 2026-12-26.*

**While the chosen model downloads, dictation uses another one that is already on the computer.** The
pill shows the download only when there is none. *By: default, 2026-12-26.*

**Previews use a shorter Whisper window (512, not 256).** 512 makes a preview pass much faster with
nearly the same text. 256 got words wrong and turned Spanish into English. The final text always
uses the full window. *By: default.*

**Every Whisper pass starts with new working memory.** Keeping it for the next pass saves only 10 to
20 ms and takes 100 MB. It also made previews detect the language in their shorter window, and about
one in ten changed. *By: default, 2026-12-26.*

**Previews aren't logged.** They were two thirds of the log. *By: Adrian, 2026-12-26.*

**In Auto, the final pass reuses the language the previews detected**, but only when at least two
previews found one and none disagreed. It saves about 200 ms. Retrying from History detects the
language again. *By: default.*

**The silence threshold stays at 0.01.** Recordings of a second or more with no speech now say "No
speech heard", and the log records how loud they were. Change the threshold once those logs show it
is wrong. *By: default.*

**Recording goes on for a moment after the hotkey**: at least 0.2 seconds, and up to 0.6 while someone
is still talking. Sound from Bluetooth microphones arrives late, and people press the key while they
finish the last word. Trimming also leaves 0.5 seconds after the last loud sound (it was 0.2), because
quiet last words were cut. *By: Adrian, who lost words; the times by default, 2026-12-27.*

**Each speech model is pinned to one exact file** and checked by SHA-256 while downloading. It isn't
checked at every launch, because hashing a file that large is slow. A failed download starts over
instead of resuming, and gives up after 30 seconds of silence from the server. *By: default.*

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

**Dictations never reach a local AI through a web proxy**, and redirects aren't followed. On a Mac, a
proxy got text meant for the same computer even when it was told to skip local addresses. *By: Adrian,
as part of the security check.*

**Settings asks before cleanup sends dictations to another computer or to Ollama's servers**, and says
so for as long as it does. It still allows both, encrypted or not, because many people run their
models on another machine at home. *By: Adrian asked for the warning; allowing both by default.*

### Recordings and data

**Voice recordings are off by default.** Audio is kept only for failed dictations, so they can be
retried from History. Settings can keep all of it. *By: Adrian, as part of the P0 fixes.*

**Turning that off deletes the audio kept so far**, after asking. Audio left by older versions, which
kept all of it, is deleted when the app starts. That is skipped if the settings file was ever damaged,
because "off" may then not be what the user chose. *By: default, from the security check.*

**History can expire after 30 days, 7 days or 1 day, or be off.** The default stays the last 500. With
History off, a failed dictation still stays until it is retried or deleted, because its words exist only
in the recording. Once retried, it goes with the next dictation. If the paste itself fails, the text is
copied. *By: Adrian, as part of the P1 fixes; the choices and exceptions by default, 2026-12-27.*

**"Clear all" also deletes the statistics and empties the log**, and so does "Delete the application data" in the Windows
uninstaller, along with everything else. An ordinary uninstall keeps the user's data. *By: Adrian, as
part of the security check.*

**The log never says what was dictated or into which app**, and stays under 1 MB. That is a few weeks,
enough to find a problem. *By: Adrian, as part of the security check; the size by default.*

**The data folder is private, not just the files in it.** That is set at every start, so it also covers
recordings and files from older versions. *By: Adrian, as part of the P1 fixes, 2026-12-27.*

**Data files are readable only by the user**, and a damaged file is backed up before it is replaced.
A file that can't be read is never overwritten. *By: default.*

### Statistics

*By: Adrian asked for the statistics and the model test, 2026-12-27; how they work by default.*

**Statistics are only numbers, kept for 90 days on this computer.** No text and no app names, unlike the
first plan from November, which was never built. They are kept even with History off, because nothing in
them says what was dictated.

**A mistake is a misheard word the user fixed**, right after dictating or in History. Rewording,
punctuation and capitals don't count. Many text boxes can't be read, so the page says how many
dictations the number is based on. A mistake nobody fixes stays unknown, so it is a way to compare
models and microphones, not a true error rate.

**The wait ends when the text is sent to the app**, not when DictaFlow has checked that it arrived,
which takes another 0.3 seconds that nobody notices. Times are shown as the typical one and the one that
1 in 10 is slower than, because a single slow dictation would distort an average.

**The model test uses a known text**, because only then is every mistake known. All models get the same
recording, and the cloud service too if one is chosen. The texts have no numbers or names, which can be
right in several ways. The hotkey does nothing during a test.

### Hotkey, clipboard and quitting

**If the hotkey can't be registered, the app still opens.** It keeps the saved hotkey and opens
Settings with an explanation, instead of picking another one. *By: default.*

**A dictation is only pasted where it started.** On a Mac that is the app, which is brought back to
the front. On Windows and Linux it is the window, and if another one is in front by then, the text is
copied and the pill says so: Windows doesn't let an app bring back another app's window, and Wayland
has no way to. *By: Adrian, as part of the security check; how it works by default, 2026-12-26.*

**Auto-send presses Enter only if the paste didn't fail and the same app or window is still in
front.** Otherwise the pill says "Not sent". Most apps never confirm a paste, so an unconfirmed one
still counts. On Wayland desktops that don't tell which window is in front, Enter is never pressed.
*By: Adrian, as part of the security check; how it works by default, 2026-12-26.*

**Auto-send also needs the window to have the same title as when the recording stopped**, so a message
isn't sent in another chat opened in the meantime. Message counts and marks for unsaved changes don't
matter. Terminals aren't checked, because they change their title all the time, and neither are windows
without a title. *By: Adrian, as part of the P1 fixes; the exceptions by default, 2026-12-27.*

**Text is always pasted with ⌘V.** Inserting it through Accessibility used to come first. That worked
once in 1,090 pastes and made one in four slower by about 80 ms. *By: Adrian, 2026-12-26.*

**The old clipboard comes back only after a confirmed paste**, with images, files and formatting.
Otherwise the transcript stays there to paste by hand. Anything copied during the paste is kept.
Over 256 MB or 2 seconds, only the text is saved. *By: default.*

**With permission for only some apps, DictaFlow pastes into those and copies elsewhere.** macOS 27.3 lets
the user choose apps, and drops ⌘V in all others without an error, so the app being dictated into is
checked each time. *By: default.*

**The first dictation that may not be pasted opens Settings → Permissions**, once per start. Otherwise a
new user only sees "Copied" and doesn't learn that macOS needs a permission. *By: Adrian, as part of the
macOS 27.3 fix; how it works by default, 2026-12-26.*

**Dictations on the clipboard are marked as private and stay on this computer.** Clipboard managers and
the user's other devices skip them, so they can't be pasted on an iPhone. Text copied with a button in
History is an ordinary copy. *By: Adrian, as part of the security check.*

**A dictation left on the clipboard is cleared after five minutes**, unless something else was copied.
It is still in History. On Wayland it stays, because checking the clipboard there can take the focus
away from the user's window. *By: default, from the security check.*

**On macOS the app exits without running C++ cleanup.** Whisper's cleanup crashes if a model is
loaded, and macOS frees the memory anyway. *By: default.*

**The control socket exists only on Linux.** On a Mac it let any program start the microphone.
*By: Adrian, as part of the P0 fixes.*

### Builds and security

**Library and Rust versions are pinned**, so a new release can't break the build overnight.
*By: Adrian.*

**Nothing is built, checked or stored on GitHub.** It holds the code and release pages with notes and a
link. GitHub Actions is switched off for the repository, and its workflow files are gone. Builds and
checks run on our own machines: run the format check, clippy and tests before committing. *By: Adrian.*

**The app is compiled for size, without library parts it doesn't use.** The program went from 10.7 to
6.3 MB. Whisper is still compiled for speed. A release build also drops the Tauri commands that pages
aren't allowed to use, so a page that needs another one must also get it in
`capabilities/default.json`. *By: Adrian, 2026-12-26.*

**Tauri 2.13 was its own change**, tested apart from the bug fixes, because it replaces the window,
tray and web view code. Library updates must work with the pinned Rust version:
`CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo update -p <crate>` takes care of that.
*By: Adrian.*

**On Windows the pill can't take focus.** From Tauri 2.13, showing it would otherwise pull focus from
the app being dictated into. *By: default.*

**The installer leaves only one DictaFlow on the Mac.** It deletes its build copy, and keeps the
previous version as a single zip in `src-tauri/target`, because macOS lists any second `.app`.
*By: Adrian.*

**There is no Mac App Store version.** The store's sandbox doesn't let an app paste into others, and the
best-known dictation apps offer their Mac versions as downloads too. *By: Adrian, 2026-12-26.*

**Signing keys are imported for named tools only**, never with `-A`, which lets every app use them.
*By: default.*
