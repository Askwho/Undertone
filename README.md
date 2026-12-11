# Undertone

A quiet podcast and audiobook player for listening while you game.

Undertone lives in your system tray, and a hotkey brings up its controls over your game. It
balances the game against what you're listening to by itself: the game goes down a little
while you listen, the voice lifts over loud moments, and playback drops out of the way when
your friends talk in Discord.

Windows 10 and 11 (64-bit). Free and open source.

![Undertone's Listen now page](docs/listen-now.png)

## Install

1. Go to the [latest release](https://github.com/Askwho/Undertone/releases/latest) and
   download `Undertone_x.y.z_x64-setup.exe`.
2. Run the installer. It installs for you only (no administrator prompt) and starts
   Undertone.

> **Windows may warn you first.** Undertone isn't signed with a paid certificate, so
> Windows SmartScreen may say "Windows protected your PC". Click **More info**, then
> **Run anyway**. Your browser may also ask whether to keep the download.

Undertone updates itself. When a new version is out, *Settings* says so and the sidebar
shows "Update". One click installs it, and Undertone never updates without asking.

## Getting started

- **Add your podcasts.** Search by name or paste a feed address under *Add a podcast*.
  Moving from another app? Most podcast apps (Pocket Casts, Overcast, Podcast Addict,
  AntennaPod and others) can export your subscriptions as an **OPML** file. Import it from
  the welcome screen or *Add a podcast*.
- **Add your audiobooks.** At first launch, Undertone looks in the usual places
  (`Documents\Audiobooks`, `Music\Audiobooks`, `Audiobooks` in your home folder, and
  Libation's `Books`). You can add other folders in *Audiobooks* under *Folders*. Nothing
  is copied, moved or changed.
- **Try it in a game.** Press `Ctrl+Alt+P` for the in-game controls. They show over games
  in **borderless** or **windowed** mode. In exclusive fullscreen, nothing can be drawn
  over the game, though the hotkeys and media keys still work.
- **Keep it in the tray.** Closing the window keeps Undertone playing in the tray. To stop
  it, right-click the tray icon and choose Quit Undertone. You can also set it to start
  with Windows in *Settings* under *Undertone*.

## What it does while you game

![The in-game controls](docs/in-game.png)

- **In-game controls.** `Ctrl+Alt+P` opens a small panel over your game with play, skip,
  speed, and two sliders: one for the podcast and one for the game. Closing it (`Esc`, or
  clicking back into the game) hands focus straight back.
- **Hotkeys that don't interrupt.** Play/pause, skip, volume and game-level hotkeys work
  anywhere, including inside games, and show a brief pop-up that never takes focus.
  Keyboard media keys, the Windows media flyout and the Game Bar widget work too.
- **Follows the game.** Undertone watches the Windows volume mixer and follows the app in
  front that is making sound. If you prefer, you can pin one app in *Settings*.
- **Turns the game down while you listen.** Set a level once and Undertone remembers it
  for each game, then brings the game back up when you pause. Quitting puts every game's
  volume back, and the next launch does the same if Undertone ever crashed.
- **Lifts the podcast over loud moments.** Raises the voice by a few dB over explosions or
  music, without clipping.
- **Ducks under voice chat.** When Discord, TeamSpeak, Mumble and similar apps make sound,
  the podcast drops so you hear your friends, then comes back.
- **Smart rewind.** Coming back after a break backs up a few seconds, and further the
  longer you were away.
- **Pauses when your output changes.** Switching or unplugging headphones or speakers
  pauses playback.

## Listening

- **Playback speed.** Set speeds from 0.5× to 3×, remembered per podcast and per book.
- **Trim silence.** Undertone maps the pauses in each episode as it downloads and skips
  the dead air, leaving a little so speech keeps its rhythm. Three strengths.
- **Same loudness for everything.** Quiet shows and loud ones play at the same level.
- **Voice clarity.** Evens out quiet guests and loud laughs.
- **Chapters.** Read from the file or the feed, with marks along the scrubber.
- **Sleep timer.** Fades out after a set time, or stops at the end of the episode or
  chapter.
- **Up next and the Inbox.** Drag to reorder your *Up next* queue, and use the *Inbox* to
  go through recent episodes, queue what you want and dismiss the rest.
- **Skip intros and outros.** Set skip times per podcast, and automatically queue new
  episodes from chosen podcasts.
- **Shuffle.** Let Undertone pick: from every podcast, the Inbox or chosen ones, by length
  and age, a number of episodes or a few hours of listening, every podcast with an equal
  chance. Or press *Random episode* on a podcast's page.
- **Filter by length.** Show only long episodes (or short ones) in the Inbox, *New
  episodes* and on a podcast's page.
- **Pocket Casts.** Connect your account under *Settings* and what's played (and your
  place in each episode) stays the same in both, for the podcasts you follow in both. It
  uses the protocol Pocket Casts' own apps use, as there is no public one.
- **Keeps your place.** Comes back where you were after quitting, a restart or a crash.

## Audiobooks

![The audiobook shelves](docs/audiobooks.png)

- **Played from your own folders.** Supports M4B, M4A, MP3 and most other formats. One M4B
  with chapters is a book, a folder of MP3s is a book with a chapter per file, and numbered
  parts of one book are put together.
- **Shelves.** Books in the same folder or series share a shelf. A numbered series stays
  in order, and finishing one book starts the next. Undertone knows the reading order of
  some long series (Discworld, for one) and can lay a shelf out by its threads, in order,
  or A to Z.
- **Only one copy of each book on the shelf.** If you have a book twice (say, a sample and
  the full book, or two editions), the best copy goes on the shelf. The others are kept to
  one side, a click away.
- **Your place in every book.** Kept even if you rename or move the files. Each book keeps
  its own speed and silence trimming, and bookmarks are on the book's page.
- **One key between your book and your podcast.** `B` (or `Ctrl+Alt+B` anywhere) switches
  between them, and each waits where you left it.

## More than one PC

Undertone on your other PCs, such as a laptop, can stay in step with this one: the same
podcasts, the same Up next and Inbox, and your place in every episode and audiobook. Stop
on one PC and press play on another to carry on from the same spot.

No PC is in charge. Each one downloads its podcasts straight from where they are
published, so each carries on by itself when the others are off, and catches them up when
they are back. While two are on together they move in step: pause on one and the other is
there too.

1. On a PC that already has Undertone set up, open *Settings*, go to *Your other PCs* and
   press **Add a PC**. A six-digit code appears.
2. On the new PC, open the same section, press **Find PCs** (or type the first PC's name or
   address), enter the code and press **Join**. Tick the box to bring over your hotkeys,
   speeds and game levels as well.

Joining replaces the new PC's podcasts, Up next and places with the shared ones. A copy of
its library as it was is kept beside it (`library-before-pairing-….db`). Pairing needs
both PCs on the same home network; after that they find each other wherever they are, if
you set up the hub or an internet address (below). Each PC keeps its own hotkeys, game
levels and other settings.

**Audiobooks** stay on the PC whose folders they are in, and show on the others' shelves
marked with that PC's name. They play from there while it is on. To listen while it is off
(a laptop on a trip, say), choose **Keep a copy on this PC** on the book first.

### Away from home, and while the others are off

Two PCs that are on at the same time keep each other up to date directly. For a PC to catch
up on what another did while it was off, with neither on at the same time, they need
somewhere to leave it:

- **A hub** holds what changed for PCs that are off. It is a small Cloudflare Worker you
  deploy to your own Cloudflare account (the free plan is plenty); see
  [hub/README.md](hub/README.md). Everything left there is sealed on your PCs with a key
  only they have, so the hub can't read it. Set its address on one PC under *Your other
  PCs*; the others pick it up.
- **An internet address** for a PC lets the others reach it away from home, to stay in
  step and to play its audiobooks. Undertone doesn't open anything on your router: point
  something that reaches your PC from the internet, such as a
  [Cloudflare tunnel](https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/),
  at `http://127.0.0.1:47810`, and type its `https://` address there.

Without either, PCs keep in step whenever they are on at home together.

If one PC can't find or reach another at home, check these:

- When Windows asks whether to let Undertone through the firewall, allow it on private
  networks. If your home network is set to *Public*, set it to *Private* in Windows
  Settings (*Network & internet*, then your connection), or allow Undertone for public
  networks as well.
- A VPN can block your home network. Most have a setting to allow LAN connections.
- Undertone listens on TCP port 47810, and PCs find each other on UDP port 47811.

Only PCs paired with a code get in. At home the connection is not encrypted, so use this on
a home network you trust; an internet address must be `https://`.

**From 0.7:** PCs that shared a library in 0.7 move over by themselves once both run 0.8.
The PC whose library was shared keeps it, and becomes the first of the PCs in step; the
other takes it up, keeping a copy of its own old library.

## Keyboard

Press `?` in the window or in the in-game controls to see all of these.

| Action | Main window | In-game controls |
|---|---|---|
| Play or pause | `Space` | `Space` |
| Skip back, forward | `←` `→` | `←` `→` |
| Previous, next chapter | `Shift+←` `Shift+→` | `Shift+←` `Shift+→` |
| Podcast volume | `Ctrl+↑` `Ctrl+↓` | `↑` `↓` |
| Game volume | | `Shift+↑` `Shift+↓` |
| Mute | `M` | `M` |
| Slower, faster | `[` `]` | `[` `]` |
| Trim silence | | `T` |
| Sleep timer | | `S` |
| Next in Up next | `N` | `N` |
| Audiobook or podcast | `B` | `B` |
| Search | `/` or `Ctrl+F` | |
| Settings | `Ctrl+,` | |
| Close | `Esc` closes the top panel | `Esc` returns to the game |

Hotkeys that work everywhere, including inside games (change them in *Settings*):

| Action | Default hotkey |
|---|---|
| In-game controls | `Ctrl+Alt+P` |
| Play or pause | `Ctrl+Alt+Space` |
| Skip back, forward | `Ctrl+Alt+←` `Ctrl+Alt+→` |
| Podcast volume | `Ctrl+Alt+↑` `Ctrl+Alt+↓` |
| Game volume | `Ctrl+Alt+Page Up` `Ctrl+Alt+Page Down` |
| Slower, faster | `Ctrl+Alt+[` `Ctrl+Alt+]` |
| Next in Up next | `Ctrl+Alt+N` |
| Audiobook or podcast | `Ctrl+Alt+B` |

**Tray icon:** click to open the window, middle-click to play or pause, or right-click for
the controls.

## Problems

- **The in-game controls don't show over my game.** Switch the game to borderless or
  windowed mode. Exclusive fullscreen hides every overlay, though the hotkeys still work.
- **A hotkey doesn't work.** Another app may already use it. Under *Settings*, *Hotkeys*
  shows a warning above the list naming any hotkey it couldn't register, so you can pick
  another.
- **The game didn't get its volume back.** Start Undertone again. It puts back any volume
  it changed.

Something else? [Open an issue](https://github.com/Askwho/Undertone/issues/new/choose)
and attach `undertone.log` from `%LOCALAPPDATA%\com.undertone.player\` if you can.

## Privacy

No account, no tracking, no analytics. Undertone connects only to the podcast feeds you
follow, Apple's podcast directory when you search for a podcast, and GitHub to check for
updates (which you can turn off in *Settings*). Everything else stays on your PC, unless you
keep your PCs in step: then they talk to each other, and to your own hub if you set one up,
which only ever holds what they have sealed.

## Where things are kept

- Library and settings: `%APPDATA%\com.undertone.player\` (with `sync.json`, this PC's
  key to the PCs in step with it: keep it private)
- Downloaded episodes, artwork and the log: `%LOCALAPPDATA%\com.undertone.player\`
  (copies of audiobooks kept from another PC are in its `kept` folder)
- Your audiobooks stay where they are. Undertone only ever deletes files in its own
  download folder.

To uninstall, open Windows Settings and go to *Apps*. The uninstaller asks whether to
delete your library too; leave that unticked to keep it in case you come back.

## Stream Deck and macros

When Undertone is already open, launching `undertone.exe` with one of these flags controls
it: `--toggle`, `--play`, `--pause`, `--next`, `--skip-back`, `--skip-forward`,
`--speed-up`, `--speed-down`, `--overlay`, `--swap` (audiobook or podcast),
`--scan-books`, `--import <file.opml>`, `--quit`. Pass `--hidden` to start it in the tray.

The installed copy is at `%LOCALAPPDATA%\Undertone\undertone.exe`.

## Building from source

See [BUILDING.md](BUILDING.md).

## Licence

[MIT](LICENSE).
