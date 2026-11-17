# Muse PC: UI design language

Status: v0.2, 2026-11-16. Companion to DESIGN.md. Every contested UI
choice was settled by matrix (DECISION_MATRICES.md, M14-M20); this
document is the language those winners produce.

Direction correction (2026-11-16): v0.1's execution — a generic dark
chat app with rounded cards and emoji icons — was rejected by Darek
as looking like every AI app. v0.2 gives Signal its physical form:
**the window is an instrument.** References studied live: Teenage
Engineering hardware (light industrial panels, one bold color,
printed spec text, embossed marks) and vintage field-instrument
panels (etched caps labels, corner screws, calibration records).
The v0.1 mockup is superseded by `mockup-main-window-v2.html`; the
generated brand mark (two nodes, one arc, gauge ticks) lives in
`assets/`.

## The language: Signal

One idea: **the link is a signal between two minds, and the UI's job
is to show that signal honestly.** Is Muse connected? Is it working?
Does it need you? Those three questions are answerable from any
screen, any window state, including the tray icon, in under a second.
Everything else is detail.

### Principles

1. **Nothing invisible.** If Muse is doing something on this PC,
   it is on screen somewhere: a task card, a status pill, a tray
   state. The console is a machine room with glass walls.
2. **Calm at idle, loud only when needed.** Idle UI is quiet grays.
   Color is spent on state and on the one thing that needs the user.
   An approval never competes with decoration for attention.
3. **One-glance status.** Link state is a pill with an icon and a
   word (LIVE, WORKING, PAUSED, NEEDS YOU, OFFLINE), identical in
   the title bar, the console, and the tray. Never color alone.
4. **Hands on the wheel.** Pause and Stop are always visible, never
   in a menu, never more than one click. The kill switch is a
   button, not a setting.
5. **Native bones, branded skin.** Windows owns what Windows owns
   (title bar behavior, file pickers, context menus, UAC). Inside
   the window, it looks like Muse, not like a web page wearing a
   window frame.

## Foundations (v0.2, the instrument build)

The chassis is **light** — warm industrial gray, like equipment —
and the screens set into it are dark. That inversion is the
identity: every AI app is a dark window; this is a machine with
displays bolted into it.

### Color

| Token | Value | Use |
|---|---|---|
| chassis | #E9E6DF | window body, warm equipment gray |
| panel | #DFDCD3 | nav and rail panels |
| panel-2 | #F4F2EC | tickets, keys, plates |
| line | #C7C3B8 | panel rules |
| ink | #1D1C19 | text, key borders, the top-plate rule |
| ink-dim | #6E6A5F | etched labels |
| lcd | #16140F | screen inset (chat, any live display) |
| lcd-text | #E8E4D8 | screen text |
| accent | #FF5A1F | signal orange: brand mark, the ask, primary key |
| live | #2E9E5B | connected |
| working | #D98E04 | job running |
| error | #D43A2F | failures, stop |

Rules: accent is brand and ask, never decoration. Status always
ships with a word and a readout, never color alone. The dark theme
(M16) inverts the chassis to warm charcoal and keeps the same LCDs;
the instrument reads as the same machine in a dark room.

### Typography (M17, refined)

- **Etched labels:** JetBrains Mono, 9.5-10px, uppercase, letterspaced
  .16em, ink-dim. Every panel, section, and readout carries one
  ("PANEL B — LINK", "JOB 014"). This is the instrument's voice.
- **Display:** Archivo (900 for the brand plate, 700 for ticket and
  slip headers). Added in v0.2: Inter alone had no physical
  character. Inter remains the body face (M17 stands for text).
- **Body:** Inter, 12-13.5px.
- **Machine output:** JetBrains Mono. If it came from the computer,
  it is mono; if a human wrote it, it is Inter.

### Space, shape, hardware cues

- Radius 2-3px everywhere: machined, not bubbly. Keys and buttons
  are bordered in ink with a hard 2px offset shadow, so they read
  as physical keys that depress.
- Panels are separated by hairline rules and carry corner screws
  on plates. The top plate carries the brand mark, the model line
  (MPC-1 · REV A), and the link readout, over a 2px ink rule.
- A **spec plate** closes the rail: model, inputs, idle draw —
  real product data printed on the unit, the way equipment does.
- Motion: 150-250ms, ease-out. Keys depress (shadow collapses).
  Streaming output appends without layout shift.
  `prefers-reduced-motion` disables everything but fades.

### Iconography

One outline family (Lucide), 1.5px stroke, 16/20px sizes. State
icons are fixed vocabulary: plug (link), play/pause, hand (needs
you), shield (tiers), scroll (audit), monitor (devices).

## Layout (M14 winner)

Main window, three zones:

```
┌────────┬──────────────────────────────┬───────────────┐
│  NAV   │  CHAT (embedded Muse)      │  CONSOLE RAIL │
│ Chat   │                              │  ● LIVE       │
│ Devices│                              │  Task card    │
│ Audit  │                              │  Approval card│
│ Settings                              │  Activity     │
│        │  [ message input ]           │               │
└────────┴──────────────────────────────┴───────────────┘
```

- **Nav (left, 208px):** Chat, Devices, Audit Log, Settings. Bottom:
  the signed-in account chip and the Pause button, always visible.
- **Chat (center, flexible):** the embedded Muse chat (DESIGN.md
  section 8). It is the largest zone because conversation is the
  primary surface; the app is a chat with a machine room attached,
  not a dashboard with a chat tab.
- **Console rail (right, 320px):** link status pill and device name
  at top; the current task card; the approvals stack; a short
  activity feed (last 5 audit events). Under 900px window width the
  rail collapses to a bottom sheet over the chat, opened by the
  status pill, which becomes a bottom bar. Nothing in the rail is
  ever more than one click away at any size.
- **Other views replace the center zone only.** Devices, Audit, and
  Settings render where Chat was; nav and rail persist, so status
  and Pause never leave the screen.
- **Tray:** icon carries the state dot; menu is status line, Pause/
  Resume, Open, Quit. A badge count appears when approvals wait.
- **Global hotkeys:** configurable; defaults: Ctrl+Shift+Space
  pause/resume the link, Ctrl+Shift+M show/hide the window.

## Components (the working set)

- **Link readout + signal meter.** The top plate states the link
  in words (LINK: LIVE) with channel detail etched under it; Panel B
  adds a segmented signal meter (bars, like a field radio) and
  numeric readouts: RTT, uptime, idle draw, queue. Numbers, not
  vibes: the 0% idle promise is displayed, not claimed.
- **Job ticket.** A running task is a printed job ticket: perforated
  edge, ticket number, fields joined by dotted leaders (SCENE …
  VALLEY_04.BLEND), progress as a row of tick segments, the live
  log tail in mono, and a bordered STOP JOB key. Failed jobs keep
  their ticket, stamped in error red; nothing fails silently.
- **Authorization slip.** Approvals are paper slips pinned to the
  panel: orange top rule, punched hole, the request in plain words,
  the exact path or command in mono, and three hardware keys:
  AUTHORIZE (solid orange), DENY, ALWAYS. Stacks in arrival order;
  the tray badges the count; an OS toast fires only if the window
  is unfocused (M19).
- **Master toggle.** Pause is a physical switch on Panel A labeled
  LINK POWER, state shown in words (ON/OFF). It is a control on the
  machine, not a menu item.
- **The Record.** The audit log presents as the unit's calibration
  record: timestamped entries, dotted rules, UNDO offered inline
  where a shadow copy exists (A5).
- **Device row.** Name, platform, last seen, capability chips
  (GPU, Blender, Studio), a Revoke action behind a confirm.
- **Tier control.** Segmented three-way control per capability
  (Allow / Ask / Never) in Settings, with the defaults from
  DESIGN.md section 7. Changing a tier is instant and audited.
- **Audit row.** Time, actor (Muse / playbook / you), action in
  plain words, mono detail expandable, Undo button when the action
  has a shadow copy (A5).
- **Empty states.** One line of Inter at 28px, one line of dim
  explanation, one action. No illustrations of mascots holding
  tools.

## Voice in the UI

Short, plain, specific. Buttons are verbs (Approve, Deny, Pause,
Resume, Revoke). Errors say what happened and what happens next
("Render stopped: the PC went to sleep. It will resume on wake."),
never error codes alone; codes go in the mono detail line where
they belong. No exclamation marks, no "Oops", no anthropomorphism
in system copy: the app is the machine room, Muse's personality
lives in the chat.

## Accessibility (requirements, not goals)

WCAG AA contrast on all text; full keyboard path for every action
including approvals (focus lands on the newest approval card when
the window is focused); screen-reader announcements for state
changes and task completion; status never carried by color alone;
reduced-motion honored; 200% display scaling without clipped
controls (the floor machines in DESIGN.md section 2 run old
monitors at 125-150% as often as not).

## Decisions on record

M14 layout: chat center + console rail (86). M15 style: Signal
custom (78). M16 theme: system-follow, dark reference (62).
M17 type: Inter + JetBrains Mono (71, tie broken on cross-platform
consistency). M18 accent: signal orange (68). M19 approvals:
console cards + tray badge + toast (80). M20 components: Radix
primitives with custom Signal styling (90).
