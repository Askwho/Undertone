# Changelog

## 0.9.1 (11 December 2026)

- **Web links open again.** *Open the page* when connecting Pocket Casts, and the website
  links on episodes, podcasts and chapters, did nothing: Undertone wasn't allowed to open
  web addresses. While connecting Pocket Casts, the address now shows too, in case your
  browser doesn't open.

## 0.9.0 (11 December 2026)

### Pocket Casts

- **Played in one, played in both.** Connect your Pocket Casts account under *Settings*,
  *Pocket Casts*, and what you finish here shows as played there, and what you finish on
  your phone shows as played here, for the podcasts you follow in both.
- **Your place too.** Start an episode on your phone and carry on here, or the other way
  round. You can turn this off and keep only what's played in step.
- **Signing in.** Undertone shows a code to approve on the Pocket Casts website, signed in
  however you sign in there (Google and Apple too). The sign-in is kept in Windows'
  Credential Manager.
- **The first sync** meets your two libraries: played on either side counts as played on
  both. After that, Undertone checks every five minutes.
- Pocket Casts has no public way in for other apps, so this uses the one its own apps use.
  It may stop working if they change it.

### Shuffle

- **A new Shuffle page.** Pick from every podcast, the Inbox, or the podcasts you choose,
  by length and by age (*over a year ago* digs into back catalogues). Ask for a number of
  episodes or for **hours of listening**, counted at the speed you play each podcast.
- **Fair to every podcast.** By default each podcast gets the same chance, so a daily news
  show with thousands of episodes doesn't drown out a monthly one.
- Swap or drop any pick, then play them, add them to *Up next*, or replace *Up next* with
  them. Each can be undone.
- **Random episode** on every podcast's page, and **Shuffle** on *Up next*, which puts it
  in a random order once (with Undo).

### Lengths

- **Episode lengths were wrong** for most podcasts that write them as minutes and seconds
  (`9:35` was read as 9 seconds). They're read properly now, and the stored ones are put
  right the first time 0.9 starts: every feed is read again in full once.
- **Filter by length.** The Inbox, *New episodes* and each podcast's page have a *Length*
  button: under 15 minutes, an hour or longer, two hours or longer, and more. The choice
  holds on every page until you clear it. *Dismiss the day* only dismisses what is shown.

## 0.8.0 (9 December 2026)

### Your PCs, in step

- **No PC is in charge any more.** In 0.7 a second PC used the main PC's library and needed
  it on. Now every PC keeps its own whole library, and they stay in step: the same
  podcasts, Up next, Inbox, played and dismissed episodes, bookmarks, and your place in
  every episode and audiobook.
- **Each PC gets its podcasts itself**, from where they are published, so each carries on
  by itself when the others are off. When one comes back on, it catches up with whatever
  is newer elsewhere, and the others catch up with it.
- **In lockstep while on together.** Pause on one PC and the other is at the same spot;
  start something new on one and the other's player picks it up.
- **Away from home too.** Set up the hub (a small Cloudflare Worker on your own account,
  in `hub/`) so a PC catches up on what another did while it was off, even when the two
  are never on at the same time. Records left there are sealed on your PCs; the hub can't
  read them. Give a PC an internet address (such as a Cloudflare tunnel) and the others
  reach it from anywhere.
- **Audiobooks stay where they are**, and show on every PC's shelf with the name of the PC
  they are on. They play from there; *Keep a copy on this PC* takes one along for when that
  PC is off.
- **Joining keeps a backup.** A PC that joins takes up the shared library, and keeps a copy
  of its own as it was.
- **From 0.7, by itself.** PCs that shared a library in 0.7 move over once both run 0.8.
  Copies of episodes kept in 0.7 are removed (episodes now come from their feeds); copies
  of audiobooks are kept.

## 0.7.2 (8 December 2026)

### Up next

- **Picking another episode keeps the current one.** The episode you turn away from goes
  to the top of *Up next* and carries on after the one you picked. A short notice says so.
- **Not every episode is kept.** It is kept if you had listened for more than five
  seconds, if it already had a place from earlier, or if it came from Up next; it is not
  kept if only just picked (a slip of the mouse), marked played, or in its last few
  seconds.
- **Next is still a skip.** Pressing N, the Next hotkey, or the in-game Next button does
  not put the skipped episode back in Up next; it keeps its place under "Pick up where you
  left off" on *Listen now*.
- **Up next puts what is playing above the list.** It sits under "Playing now" above
  "Then", and "Play from the top" keeps the interrupted episode the same way. The waiting
  estimate now uses each podcast's speed.

### One library, more than one PC

- **Use your main PC's library from another PC at home.** Turn on *Let your other PCs use
  this library* in *Settings* under *Your other PCs*, then pair the second PC with the code
  it shows. Audiobooks and episodes stream from the main PC; nothing is copied.
- **Your place follows you.** Up next, the Inbox, subscriptions and where you are in every
  book and episode are kept on the main PC. Stop on one PC and press play on the other to
  carry on from the same spot.
- **Bring your settings across** when pairing: hotkeys, speeds and game levels. Each PC
  keeps its own settings after that.
- **Keep a copy for when you're away.** Choose *Keep on this PC* on an audiobook or an
  episode (the download button does it for episodes). The copy plays even when the main PC
  is off or out of reach, and your place still goes back to the main PC: straight away
  when it can be reached, or as soon as it can again. A kept episode is removed once
  played; *Settings* shows what is kept and how much space it takes.
- **Switch back at any time** with *Use this PC's own library*. The second PC's own library
  is kept as it was.

### Also added

- **See podcasts whose feed could not be checked.** When some fail, the line under the
  *Podcasts* heading says how many (for example "5 couldn't be checked last time").
  Clicking it shows only those, and "Show them all" goes back.
- **Episode details match the row.** On a PC using another PC's library, details now offer
  *Keep on this PC* and *Remove from this PC*, like the row. Before, they said "Download",
  and pressing it could remove the copy kept on this PC.

### Fixes

- Private feed and episode addresses, carrying the subscriber's key, were written in full
  to the log file people attach when reporting a problem. Logs and on-screen errors now
  show only the site ("https://example.com/…"), and existing logs are cleaned on first
  start.
- On a second PC, places reached while the main PC is away survive restarts until sent,
  and cannot go to another library if you switch.
- A copy kept on this PC remembers places reached while the main PC was in reach, so a
  laptop taken away straight after listening carries on from there, not an older place.
- When the main PC turns up at a new address, the second PC checks it is the paired PC
  first (both PCs need this version to follow a changed address).
- A kept episode in Up next could fail to start while the main PC was away; it starts now.
- Downloads: an interrupted download carries on only if the server confirms the same
  recording, restarting otherwise; one cut short no longer counts as complete.
- Abandoned part-way downloads are removed after three days, not left outside the space
  limit.
- Audiobooks: a book gaining chapters while open plays on into them.
- Choosing another file's chapter or bookmark in a paused book plays at once; bookmarks
  after a long pause play from that exact place.
- Preparing a very long audiobook file no longer slows down.
- Extending the sleep timer in its last seconds no longer leaves the sound turned down.
- If Undertone stops unexpectedly after you lowered a game's level from 100%, the game's
  volume is put back at the next start.
- "Play next unplayed" on a long serial shown oldest first finds the first unplayed
  episode.
- With an episode's details open, keys such as Delete no longer act on the *Inbox* row
  behind it; the keyboard goes to the details and returns to the row when they close.
- Adding the first episode to Up next while nothing is loaded enables tray and in-game
  controls at once.
- Undo after marking the playing episode played returns to where you actually were.
- If an episode ends just as you pick another, the one you picked plays, and of two picks
  in quick succession the last one plays.
- Subscribing again to a podcast you already follow can no longer remove it if its feed
  fails to load at that moment.

## 0.6.0 (6 December 2026)

The first version for sharing.

- **Updates itself.** Undertone checks for a new version at launch and every six hours,
  and lets you know in Settings (and with "Update" in the sidebar). One click installs
  it: your place is saved, game volumes are put back, and the new version starts. Nothing
  is installed without asking, and automatic checks can be turned off.
- **Start with Windows.** Turn this on in Settings to launch Undertone in the tray when
  Windows starts (off unless you turn it on).
- **A new Undertone section in Settings.** Sits at the end of Settings with your version,
  update controls, and links to the project page and to report a problem.
- **A proper installer** for each release, built on GitHub. It installs for you alone,
  with no administrator prompt.
- **New data folder name.** Undertone now keeps its library in `com.undertone.player`
  folders. A library from an earlier version moves there by itself on first launch.
- The first-run search for audiobooks no longer includes a folder only one PC had.

## 0.5.1 (15 November 2026)

### Audiobooks, curated

- **A series opens in series order**, not A to Z, even when its files carry no numbers.
- **A built-in catalogue of series.** Includes the order of the books, the threads a long
  series falls into, and when each came out. Discworld is in it in full (41 novels),
  along with The Last Angel, The Human Reach, the Commonwealth Saga and The Fear Saga. A
  book is matched by its title, and by its author when it is outside the series' folder,
  so a Discworld book anywhere in the library joins the Discworld shelf. Your own
  `catalog.json` beside the library adds series or corrects them.
- **Three ways to lay out a shelf.** View a shelf by its threads (for Discworld:
  Rincewind and the Wizards, The Witches, Death, The City Watch, and so on, each in
  order), in order as one list (each book with its number and year), or A to Z. Your
  choice is remembered.
- **Automatic shelf grouping.** Shelves the catalogue doesn't know divide themselves where
  that helps: by author when they hold several people's books, or by story when titles run
  "Story - Episode". Under a story's heading, a book shows only its own part of the title.
- **Only the best edition is on the shelf.** When the same book is held more than once
  anywhere in the library, Undertone picks one: the whole book first, then a full-cast
  production, then the newest. The others stay off the shelf with the reason ("Superseded
  by …, the full-cast production") and can be put back.
- A book's page shows its thread and year, and lists its **other editions** with where
  each is.
- A book you are part-way through stays under "Carry on listening" even if a better
  edition has since been found.
- A shelf's play button resumes the book you are in the middle of, or starts the first one
  not yet heard, in series order.
- Series numbers now sit in the line under each title rather than on the cover, where they
  hid cover art that already carries them.

## 0.5.0 (14 November 2026)

### Fixed: coming back to the wrong place after a restart

- **What was playing is no longer lost when the PC restarts.** Undertone kept "the episode
  in the player" in its settings file. The window holds its own copy of the settings, read
  once at launch, and wrote the whole copy back whenever a setting was saved, a volume
  change included. So after any volume change, the file again named whatever had been
  playing when Undertone was started; on the next launch the player came up with that
  older episode, or empty if it had since been finished. Your place in the episode was
  still in the library, but nothing pointed at it. What is in the player is now kept by
  the app itself, in the library database, and the settings file no longer carries it.
- The same stale copy put back the remembered per-game volume levels set from a hotkey or
  the in-game controls. The window's copy now follows those changes.
- **Saved to the disk, not just to Windows.** The library used a mode that can lose
  everything since its last tidy-up if the PC crashes or loses power. Each change now
  reaches the disk before it counts as saved.
- **Undertone is told when Windows is shutting down**, restarting or signing out, and
  saves the second it had reached (it used to rely on the last five-second save) and puts
  game volumes back.
- Starting again after a restart backs up a few seconds, as resuming after a pause does.

### Audiobooks

- **A library of audiobooks, played from the folders they are already in.** Nothing is
  copied. See "Audiobooks" in the README for how books are recognised: single files with
  chapters, books in several parts, folders of chapters, and podcast feeds kept on this
  PC (a book still being made, read from the disk).
- Shelves for series and collections, covers from the files or the folder (a cloth
  binding with the title where a book has none), search, and a page for each book with its
  chapters, your place, bookmarks, and its own speed and silence trimming.
- Duplicates, review clips, samples, pilots and older copies are kept off the shelves,
  each with the reason, and can be put on them.
- **The player shows a book a chapter at a time**, in the window and in the in-game
  controls, with the book's own progress beside it. Chapter keys work across files; the
  sleep timer can stop at the end of the chapter.
- **One key between your book and your podcasts**: `B`, the hotkey `Ctrl+Alt+B`, the tray
  menu, the button beside the transport, or `--swap`. Each waits where you left it.
- When Up next runs out, Undertone goes back to your audiobook (it can be turned off).
- Finishing a book in a numbered series starts the next.
- Audiobooks is `Ctrl+6`; History moves to `Ctrl+7`.
- Undertone never deletes a file outside its own cache.

## 0.4.0 (12 November 2026)

- **The Inbox**, a second list beside New episodes. New episodes still lists every
  unplayed episode. The Inbox holds the recent ones (3 days, a week, 2 weeks or a month)
  for you to go through: queue what you want, dismiss the rest. Dismissing sticks. You
  can dismiss one episode, a day, everything from one podcast, or all of it, each with
  Undo; the Dismissed tab lists what you dismissed and puts any of it back. Episodes in
  Up next leave the Inbox. A podcast can be kept out of it altogether (Playback, on its
  page). The sidebar shows how many are waiting.
- Going through the Inbox from the keyboard: `↓` `↑` move, `Q` adds to Up next
  (`Shift+Q` plays next), `Delete` dismisses, `Ctrl+Z` undoes.
- **Fixed: dragging in Up next did nothing.** It relied on the browser's drag and drop,
  which Windows webviews hand to the system. Dragging is now done directly: the episode
  follows the pointer, the others slide out of its way, the page scrolls when you reach
  its edge, and Esc cancels. Drag by the handle, or anywhere on the row.
- Keep playing never picks an episode you dismissed.
- `Ctrl+Z` undoes whatever the message at the bottom is offering to undo.

## 0.3.0 (12 November 2026)

A pass over look, feel and ease of use, in the window and in the game.

### In the game

- The in-game controls list their own keys: press `?` (or the keyboard button).
- New keys there: `Shift+←` and `Shift+→` for chapters, `M` to mute, `S` for the sleep
  timer (15, 30, 45, 60 minutes, end of episode, off). The sleep timer shows in the panel.
- The pop-up for a volume hotkey shows the new level as a bar, in the podcast's or the
  game's colour.
- Fixed: clicking the desktop or the taskbar made Undertone follow "Program Manager" as
  the game, and with it every app started from the Start menu. The Windows shell is now
  never the game; whoever was being followed stays followed.

### In the window

- Right-click an episode for a menu of everything you can do with it; the same menu is
  behind the `⋯` at the end of each row. Podcasts in the grid have one too.
- Undo, from the message at the bottom, for: marking an episode played (it goes back to
  the second you left it at), removing from Up next, clearing Up next, and marking a
  whole podcast played.
- A keyboard reference (`?`), and more keys: `Ctrl+1` to `Ctrl+5` for the pages, `Ctrl+,`
  for Settings, `M` mute, `N` next, `Shift+←`/`Shift+→` chapters, `Ctrl+↑`/`Ctrl+↓`
  volume, `Esc` closes whatever is on top. The mouse's back button goes back.
- Back returns you to where you were on the page, not the top.
- The window remembers its size, position and whether it was maximised.
- Downloads show their progress on the episode, and tell you if one fails.
- Chapter buttons beside the skip buttons when an episode has chapters.
- Settings: real switches, one aligned column of controls, links that jump between
  sections, a little screen for choosing where the in-game controls appear, and each
  option explained beside it.
- A podcast's page keeps its main actions in view and moves the rest (mark all played,
  website, copy the feed address, unsubscribe) into a menu.
- The tray menu shows what is playing, with play/pause, skip and next. Middle-click the
  tray icon to play or pause.
- F5, Ctrl+R and the browser's own right-click menu can no longer reload the player in
  the middle of an episode.
- Private feeds titled "Show (private feed for you@example.com)" are shown as "Show".
- The podcast grid remembers its sort order; A to Z ignores a leading "The".
- Unmuting returns to the volume you had, not a fixed one.

## 0.2.0

Silence trimming, loudness levelling, chapters, sleep timer, per-podcast playback
options, listening totals, recovery when the player's page is killed.

## 0.1.0

The first version: library, Up next, the in-game controls, game volume management,
lift and duck, hotkeys, OPML import and export.
