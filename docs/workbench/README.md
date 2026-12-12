# Workbench design source

The tablet workbench design, copied byte for byte from the muxr design canvas "muxr tablet — three directions", page
"Workbench redesign" (canvas version 1796672555-0546, copied 2026-12-08). The canvas's other page,
"Three directions", is not part of the brief and is not copied.

These files are Design Component sources. They do not render standalone (each imports
`./support.js`, which lives in the design tool). Read them as hand-transcription references, like
`docs/tablet.html`: the inline `style` attributes carry every measurement and colour, `aria-label`
attributes name the controls, and each file's `renderVals()` holds its variants. Nothing here is
machine-checked.

## Files

| File | Frame | Size |
|---|---|---|
| `Wb-Expanded.dc.html` | 01 · Rail expanded — strip + navigator + stage | 1194x834 |
| `Wb-Strip.dc.html` | 02 · Navigator collapsed — strip only | 1194x834 |
| `Wb-Focus.dc.html` | 03 · Focus — rail hidden, terminals only | 1194x834 |
| `Wb-Map.dc.html` | 04 · Map — view all | 1194x834 |
| `Wb-Switcher.dc.html` | 05 · ⌘K switcher | 1194x834 |
| `Wb-Inspector.dc.html` | 06 · Session inspector + new session | 1194x834 |
| `Wb-Touch.dc.html` | 07 · Touch — key bar + pane menu | 1194x834 |
| `Wb-States.dc.html` | 08 · Reconnecting + read-only | 1194x834 |
| `Wb-Portrait.dc.html` | 09 · Portrait — navigator as drawer | 834x1194 |
| `Wb-Monitor.dc.html` | 10 · Monitor (Pro) | 1194x834 |
| `Wb-Process.dc.html` | 11 · Process inspector + signals | 1194x834 |
| `Wb-Connect.dc.html` | 12 · Connect, pair, keyring | 1194x834 |
| `Wb-Settings.dc.html` | 13 · Settings — terminal & appearance | 1194x834 |
| `Wb-Tokens.dc.html` | 14 · Server settings — auth tokens | 1194x834 |
| `Strip.dc.html` | Strip | 56x834 |
| `Nav.dc.html` | Navigator | 272x834 |
| `TabBar.dc.html` | Tab bar | 866x40 |
| `StatusLine.dc.html` | Status line | 866x28 |
| `SessionView.dc.html` | Session view | 866x766 |

Frames `01` to `14` compose the five shared components at the bottom of the table through
`<dc-import name="...">`; the component file is the source for that part of the frame.

Canvas rows, top to bottom: Shell — one rail, three states; Navigate — map, switcher, inspector; Terminal — touch, trouble, portrait; Server — monitor, processes, connect; Settings — app and server; Shared components.

## Notes on the canvas

The canvas carries four notes. They are reproduced verbatim.

### Rail states

```text
• expanded = strip 56 + navigator 272
• strip = 56 only (⌘\)
• hidden = 0, focus on terminals (⌘⇧\)
• hidden: swipe from the left edge peeks the rail over the stage; it hides again on the next tap in a pane
• the state is remembered per orientation; portrait starts hidden
• immersive (existing) also hides tab bar + status line
• the left-edge swipe still peeks the rail, whose foot carries Exit immersive
```

### Hardware keyboard

```text
Hardware keyboard (⌘ is the app's, ⌃ ⌥ go to the terminal)

⌘K switcher · ⌘P filter sessions
⌘\ navigator · ⌘⇧\ focus
⌘⇧M map · ⌘⌥M monitor · ⌘, settings
⌘T new tab · ⌘D split right · ⌘⇧D split down
⌘⇧↩ zoom · ⌘⇧F float · ⌘W close pane
⌘] / ⌘[ next / previous pane · ⌘1–9 tab
⌘I inspector · ⌘⇧E detach · ⌘R rename
hold ⌘ = iPadOS shortcut sheet
```

### Feature coverage

```text
connect: URL, trust (CA / trust anyway), token, QR pairing, remember 4 weeks, keyring + biometrics, getting started → 12
servers: switcher, last seen, lock, update notice → 01, 02, 04, 12
sessions: grouped by multiplexer, new / rename / kill / attach view-only, resurrectible, agents, pane map, clients, vitals → 01, 04, 06
terminal: tabs, spaces, panes, split, float, zoom, close, next, detach, key bar, copy / paste, pinch, bell, reconnect, read-only, no pane → 01–03, 07, 08
monitor: cpu, per-core, memory, disks, network, processes, signals → 10, 11
settings: font, size, cursor, theme, Pro, tokens, connection → 13, 14
not drawn, same two-pane layout: behaviour (layout refresh 1 / 3 / 5 / 10 s, bell haptic + badge), muxr pro (restore purchases), saved servers (switch, forget, delete credential), about, theme credits, server connection page
```

### The link band, other states

```text
The link band, other states (08 shows reconnecting)

• reconnecting… → no button, output stays readable
• disconnected → Retry
• session ended → Back to sessions
• pane gone (typed exit) → stage shows 'No pane open · Pick a pane to continue.' and the navigator opens on that tab
• read-only token → tab-bar tools dim, status line says VIEW ONLY, any blocked action explains itself in a toast
```
