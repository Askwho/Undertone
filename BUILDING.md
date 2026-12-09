# Building Undertone

Undertone is a [Tauri 2](https://tauri.app) app: Rust underneath, a Svelte 5 window on
top. The audio features (following the game, the mixer, media keys) are Windows only.

## What you need

- [Node.js](https://nodejs.org) 22 or later
- [Rust](https://rustup.rs) (stable)
- The Tauri prerequisites for Windows: the Microsoft C++ Build Tools and WebView2 (see
  [Tauri's guide](https://tauri.app/start/prerequisites/))

## Build and run

```
npm install
npx tauri dev                      # run with hot reload
npx tauri build --no-bundle        # release exe at src-tauri\target\release\undertone.exe
npx tauri build                    # the installer, in src-tauri\target\release\bundle\nsis
```

For quick optimised builds while developing, `npx tauri build --no-bundle -- --profile fast`
skips link-time optimisation.

A plain `npx tauri build` also tries to sign the updater files and stops without the
signing key. Builds you make yourself don't need signing: use `--no-bundle`, or set
`"createUpdaterArtifacts": false` in `src-tauri/tauri.conf.json` locally.

## Checks

```
npm run check                      # type-check the window
cd src-tauri && cargo test         # the analyser, the MP4 repackaging, the audiobook scanner and shelf, keeping in step
cd hub && npx wrangler dev         # then, in another terminal, `npm test` in hub/: the hub
```

Pushes to `main` and pull requests run `npm run check`, `npm run build` and `cargo test`
(`.github/workflows/check.yml`).

## Releases

Pushing a tag such as `v0.6.1` builds the installer on GitHub Actions and creates a draft
release (`.github/workflows/release.yml`):

1. Update the version in `package.json`, `src-tauri/Cargo.toml` and
   `src-tauri/tauri.conf.json`. Add a section for it to `CHANGELOG.md` (that section
   becomes the release notes and is shown when Undertone offers the update).
2. Commit the changes, then run `git tag v0.6.1` and `git push origin main v0.6.1`.
3. When the workflow finishes, check the draft on GitHub and publish it. Installed copies
   see the update once it is published.

The updater files are signed using two repository secrets, `TAURI_SIGNING_PRIVATE_KEY` and
`TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. The public half is in `tauri.conf.json`; installed
copies refuse updates signed with any other key.

## How it fits together

- `src-tauri/src/lib.rs`: startup, commands for the window, the tray, hotkeys and the
  command line.
- `mix.rs`: follows the game in the Windows mixer, turns it down, lifts and ducks.
- `media.rs`: the `media://` protocol that streams an episode while downloading it, and
  the download cache.
- `analysis.rs`: one pass over each episode for its pauses, loudness and chapters.
- `mp4.rs`: repackages variable-bitrate MP3s as MP4 so seeking is exact.
- `books.rs`, `bookdb.rs`, `probe.rs`, `catalog.rs`: the audiobook scanner, shelves and
  series catalogue (`src-tauri/catalog.json`).
- `sync.rs`, `syncdb.rs`: PCs in step. Every PC keeps its own whole library. What is
  shared (subscriptions, places, played and dismissed, Up next, the deck, totals, book
  options and bookmarks, and each PC's details) is a set of records keyed by names that
  mean the same on every PC (a feed's address and an episode's guid, a book's PC and its
  id there), each stamped with a hybrid logical clock; the newest stamp wins. `syncdb.rs`
  turns changes into records and records into changes (the `sync` table, one row per key),
  and mirrors the shelves of the other PCs (`books.holder`). `sync.rs` moves the records:
  directly between PCs over HTTP (port 47810, found by UDP broadcast on 47811, by
  addresses each PC publishes, or by an internet address), with server-sent events so two
  PCs on together move in lockstep; and through the hub (`hub/`), sealed with
  XChaCha20-Poly1305 under a key derived from the circle's secret. It also serves this PC's
  audiobook files, covers and analysis to the others, and keeps copies of theirs.
- `libcall.rs`: the window's one way into the library. `lib_call` runs a command
  (`dispatch`) and then records what it changed for the other PCs.
- `hub/`: the Cloudflare Worker that holds sealed records for PCs that are off (see
  `hub/README.md`).
- `smtc.rs`: Windows media controls.
- `overlay.rs`: the in-game controls window.
- `src/`: the window (`App.svelte`, `views/`), the in-game controls (`Overlay.svelte`),
  and the player (`lib/engine.svelte.ts`).

### How episodes are prepared

Everything that depends on the audio comes from one pass over the file in Rust, while the
download is still arriving. Symphonia decodes it at several hundred times real speed on a
low-priority thread and collects:

- **Pauses**: the level of every 10 ms in the voice band, against a threshold 26 dB under
  the episode's own speech level (raised above the noise floor in hissy recordings). Runs
  of a quarter-second or more make the pause map.
- **Loudness** (ITU-R BS.1770; playback is brought to -16 LUFS), **chapters**, and whether
  an MP3's **bitrate varies**.

Trimming works by seeking, so it is done only where the player lands exactly. Chromium
places itself in an MP3 by assuming a constant bitrate, which is seconds out for
variable-bitrate files. For those, once the download is complete, Undertone serves the
same audio repackaged as an MP4, which seeks exactly. It uses a generated index followed
by the original bytes; nothing is re-encoded.

### Your own series catalogue

Place a `catalog.json` file in `%APPDATA%\com.undertone.player\`, shaped like
`src-tauri\catalog.json`, to add series or correct them. A series with the same name
replaces the built-in one, and the file is read at each rescan. Additions to the built-in
catalogue are welcome as pull requests.

## Debugging and testing

- **Inspecting the window.** The main window exposes `window.undertone`
  (`{ engine, player, now, decks, ui, api, go }`).
- **Remote debugging and screenshots.** Start Undertone with
  `WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9334` set. Run a snippet
  inside it with `node tools\drive.mjs snippet.js`, or pass `--shot out.png` to capture
  the page (see the top of that file). Chrome's `chrome://inspect` can attach to the same
  port.
- **Running a separate dev copy.** To try a build without touching your library or the
  copy you use, give it its own identity:
  `npx tauri build --no-bundle --config "{\"identifier\":\"com.undertone.player.dev\"}" -- --profile fast`.
  It keeps its data under `com.undertone.player.dev` and runs alongside the real one.
  Start it with `UNDERTONE_NO_MEDIA_KEYS=1` set, or it takes the keyboard's media keys
  from the real one. To try PCs in step on one machine, build a second copy as
  `com.undertone.player.dev2` and give each its own `UNDERTONE_PORT` and
  `UNDERTONE_DISCOVERY_PORT` (say 47820/47821 and 47830/47831), `UNDERTONE_PC_NAME`, and
  debugging port; pair them by typing `127.0.0.1:47820`.
- **Testing audio analysis and repackaging.** Set `UNDERTONE_TEST_AUDIO` to a `;`-separated
  list of files and run `cargo test --lib analyse_files -- --nocapture` to print what the
  analyser hears in each. Set `UNDERTONE_TEST_MP3` to an MP3 path and run
  `cargo test --lib remux_file -- --nocapture` to write a repackaged copy beside it for
  checking with ffprobe.
- **Testing the audiobook scanner.** To see what the scanner makes of real folders without
  touching a library, set `UNDERTONE_TEST_LIBRARY` to a `;`-separated list of folders and
  run `cargo test --lib scan_library -- --nocapture` (add `UNDERTONE_TEST_VERBOSE=1` for
  each book's first files and chapters).
- **Testing file probing.** Set `UNDERTONE_TEST_BOOKS` to a list of audio files and run
  `cargo test --lib probe_files -- --nocapture` to print what is read from each.
- **Window capture and hotkey scripts.** For design review without a test copy on screen,
  `tools\park.ps1 -Title Undertone` shows its window off-screen (pages only draw while
  shown), then `node tools\drive.mjs --shot out.png` captures it. By default it looks for
  a process named `undertone-dev` (copy the dev build's exe as `undertone-dev.exe`), or
  pass `-Process undertone` if the build kept its own name. `tools\shot.ps1` captures a
  window as Windows draws it, even when covered; `tools\keys.ps1` sends a key chord for
  testing hotkeys.
