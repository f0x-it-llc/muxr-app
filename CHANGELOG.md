# Changelog

What changed in each release of the Muxr app for iPhone, iPad and Android.
Versions are the store versions, and dates are release dates.

## 1.0.5 - Unreleased

### Added

- Phones: a Go to search on the home screen that jumps to a session, tab, pane or server by name.
- Phones: in the terminal, the session's name in the bar opens one sheet with its tabs, panes and pane actions. Rename, detach, kill, immersive mode and the attached clients are on its More page.
- Phones: when an agent is waiting for an answer, an answer row above the keyboard replies without leaving the pane.
- Tablets: an Overview page that shows every session on the server as a pane map.
- Tablets: Go to finds sessions, tabs, panes and actions, and a keyboard shortcuts sheet lists the chords a hardware keyboard can use.
- Server monitor: detail pages for memory, disks and network, with history on memory and network.
- App settings: a touch feedback switch.

### Changed

- Phones: the home screen is one list of sessions. Agents that need you sit on top, and the screen shows one notice at a time, such as reconnecting, an unverified connection or a read-only token.
- Phones: the server's name at the top opens a server menu to switch server, add one, lock, and open the monitor, server settings or app settings.
- Tablets: one layout for every screen. A sidebar lists the server's sessions and agents and folds to a narrow strip, and one bar above the terminals carries the session's tabs and actions. The sidebar remembers whether it was open separately for portrait and landscape.
- Tablets: the terminal shows the tab's other panes beside the attached one, on a muxrd that streams panes. The Show all panes switch in app settings turns this off.
- Tablets: the key bar is shorter, with a second page for function keys, and shows answer keys while an agent is waiting.
- Server monitor: the monitor opens on four numbers (cpu, memory, disk and network) and each opens its detail page.
- Unlock is one button, and the Connect screen puts the QR scan first. The server's certificate has its own row and sheet. While connecting, the screen says which step it is on and can be cancelled, and a failure stays on the form with what went wrong and a Try again button.
- Settings are regrouped into shorter sections, and server settings show the backend versions and the muxrd update.
- Selected rows no longer use the accent colour, which is kept for the main action, focus, the caret and links. The colour for a waiting agent is distinct from the accent in every theme.
- Works with the same muxrd versions as before.

### Removed

- The backend version chips and the vitals row on the sessions screen. Versions are in server settings, and vitals are in the monitor.
- The server switcher button and its card carousel. Use the server menu.
- The panes and tabs side sheet and the key rail's panel on phones, and the docked pane rail on tablets. Use the session sheet on phones and the sidebar and bar on tablets.
- Sessions are no longer grouped by multiplexer in collapsing cards.

### Fixed

- Terminal: backspace on the on-screen keyboard now deletes text the keyboard did not type itself: a command recalled from history, an accepted shell suggestion, and text typed from another device.
- Terminal: picking a word from the keyboard's suggestions replaces the typed word correctly, and deleting an emoji no longer removes the character before it.
- Terminal: after pinching a pane to fullscreen, a tap brings up the keyboard and the pane stays fullscreen.

## 1.0.4 - 2026-12-08

### Added

- tmux sessions, on a muxrd with the tmux backend (muxrd 0.5.6 or later).
- rex sessions, on a muxrd with the rex backend (muxrd 0.5.7 or later).
- Themes: 97 colour schemes, dark and light, on Android and iOS. Pick one in app settings under theme; the app and an attached terminal change at once, and the choice is kept across launches. Muxr Dark, Muxr Light and Gruvbox Dark are free, and every other theme needs Muxr Pro. The `theme credits` page in app settings and `assets/themes/NOTICE.md` credit the theme authors.
- Server monitor (Muxr Pro): a vitals row on Sessions with cpu, memory and the fullest disk, and a monitor screen with cpu, memory, disks, network and processes. It needs muxrd 0.5.6 or later with monitoring turned on in muxrctl or muxrd's config. When the store cannot be reached, the monitor shows "Couldn't check Muxr Pro" with a retry instead of the upgrade sheet.
- Server monitor: a cpu page with per-core use and history.
- Server monitor: a process list with filter and sort, and a process sheet to Terminate, Kill or send other signals (not with a read-only token).
- Without Muxr Pro the vitals row is a teaser that can be dismissed.
- Hardware keyboards: Page Up and Page Down, the Ctrl, Alt and Shift forms of arrows, Home, End and F1 to F12, and Ctrl+Space. Together with arrows, Home, End, Insert and Delete, these reach the terminal from a hardware keyboard.
- Split right and split down from the terminal, on a muxrd that supports it (0.5.7 or later).

### Changed

- Sessions are grouped by multiplexer in cards that collapse, and each session is one row. An info button opens the session's layout, clients, agents and a pane map, with attach (view only with a read-only token), and rename and kill where the session allows them (not on herdr, not with a read-only token). Backend version chips sit under the app bar. On tablets the grouped list sits beside the selected session's details, including its pane map.
- Terminal on phones: the key bar is now a key rail with esc, ctrl, alt and tab, each with swipe-up alternates; an arrow nub (drag for arrows, hold for Home, Page Up, Page Down, End and Delete); a context key; and a panel with tabs and pane actions (split, zoom, float, next pane, rename, detach, close). Zoom and float are hidden on backends that show one pane at a time.
- The Muxr Pro sheet lists the server monitor and all themes beside multiple servers.
- The Connect screen names tmux and rex.

## 1.0.3 - 2026-11-27

### Added

- Settings is now three screens: app settings (terminal appearance, layout refresh, bell, Muxr Pro, saved servers and about), server settings for the connected server only (endpoint, TLS, latency, backend versions, saved credential, forget, lock and disconnect), and an auth tokens page (filter, read-write or read-only, copy name, revoke and create).
- App settings opens without a server, from a gear on the Connect screen.
- Server settings shows the muxrd version the server runs, with a chip when the server reports a newer release.
- After connecting to, or switching to, a server with a newer release, the app bar shows "muxrd <version> is available" for a few seconds, once per connection. The notice needs muxrd 0.5.5 or later; older servers show their version only.
- Paste: a long press on a blank cell offers Paste, and a selection offers Copy and Paste. Pasted text has control characters removed and is sent as bracketed paste.

### Changed

- On herdr, new panes, tabs and spaces open in the space the phone is viewing, and no longer move the focus of a desktop client. This needs muxrd 0.5.4 or later.
- Typing `exit` in the attached pane no longer closes the screen. It shows "No pane open" so you can pick another pane.
- On tablets, a pane rail card is a single press target.
- Switching to another saved server opens that server's sessions.
- Android 10 or later is required.

### Fixed

- A connection that finishes while a settings screen is open always lands on Sessions, where Back asks before disconnecting.
- Deleting a saved credential or forgetting a server revokes its token only when that server is the one connected.
- The token list reloads after switching servers, and never shows another server's tokens.
- Forgetting a server while the app is retrying to reconnect to it stops the retries.
- When a pane was created but the screen could not move onto it, the app says so and refreshes, instead of reporting a failure.

Earlier releases predate this file.
