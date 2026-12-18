# Push 1 MIDI protocol reference

There is no official documentation. Sources and how far each fact is trusted:

- **[A]** axoloti objects by rbrt (`axoloti-contrib/objects/rbrt/push`)
- **[H]** hardpush (`Carlborg/hardpush`, `hardpush.ino`)
- **[R]** recalled from Ableton's Push remote script — *not* cross-checked
  against a source in this project; verify with `pushtest` before relying on it.

Status column: `2src` = two independent sources agree, `1src` = one source,
`recall` = [R] only. Nothing is hardware-verified yet; see `PLAN.md`.

## USB

| Fact | Value | Status |
|---|---|---|
| VID:PID | `09E8:0015` (Akai) | recall |
| Class | USB MIDI, class compliant, two ports | recall |
| Port 1 "Live" / port 2 "User" | ALSA: `Ableton Push Live Port` / `Ableton Push User Port` | **verified** (seen on the owner's machine) |
| Channel | everything on MIDI channel 1 | 2src |

**Verified by the owner:** the tools work on the User port without sending any
mode SysEx; the Live port did not work out of the box.

hardpush works on the default port after sending the mode SysEx with value 0.
The axoloti objects send to host port index 2 (unclear whether 0- or 1-based).
The **User** button toggles the device between the two ports by itself — to be
checked what exactly happens when it is pressed without Live.

## Input (Push → host)

| Control | Message | Status |
|---|---|---|
| Pads | Note on/off 36..99, bottom-left = 36, row major (x + 8·y); velocity = hit strength | 2src |
| Pad pressure | Channel pressure by default; poly pressure after SysEx `5C` = 0 | 1src [H] |
| Buttons | CC, 127 = down, 0 = up (table below) | 2src |
| Encoders 1-8 | CC 71..78, relative 7-bit two's complement (1 = +1, 127 = −1) | 2src |
| Tempo / Swing encoder | CC 14 / CC 15, same encoding | 2src |
| Master encoder | CC 79 | recall |
| Encoder touch | Note on 127 / 0: notes 0..7 encoders 1-8, 8 master, 9 swing, 10 tempo | recall |
| Touch strip | Pitch bend (14 bit) + note 12 for touch | [H] pitch bend, touch note recall |
| Footswitches | CC 64, CC 69 | CC 64 [H], 69 recall |

### Button CCs

| CC | Button | CC | Button |
|---|---|---|---|
| 3 | Tap Tempo | 9 | Metronome |
| 20–27 | Upper display row (L→R) | 102–109 | Lower display row (L→R) |
| 28 | Master | 29 | Stop |
| 36–43 | Scene / time division column; 43 = "1/32t", 36 = "1/4" (**verified**; 1/32t assumed to be the top button) | | |
| 44 / 45 / 46 / 47 | Left / Right / Up / Down | 48 / 49 | Select / Shift |
| 50 / 51 | Note / Session | 52 / 53 | Add Effect / Add Track |
| 54 / 55 | Octave Down / Up | 56 / 57 | Repeat / Accent |
| 58 / 59 | Scales / User | 60 / 61 | Mute / Solo |
| 62 / 63 | In / Out | 85 / 86 | Play / Record |
| 87 / 88 | New / Duplicate | 89 / 90 | Automation / Fixed Length |
| 110 / 111 | Device / Browse | 112 / 113 | Track / Clip |
| 114 / 115 | Volume / Pan & Send | 116 / 117 | Quantize / Double |
| 118 / 119 | Delete / Undo | | |

The CC *ranges* are confirmed by [A]; the individual names inside a range and
the top/bottom orientation of 36–43 are recall. `pushtest explore` prints the
name for every press, which is the way to verify them.

## LEDs (host → Push)

Button LEDs are set with the button's own CC, pads with note-on, channel 1.

| Kind | Where | Values | Status |
|---|---|---|---|
| Mono | all other buttons | 0 off, 1 dim, 2 dim blink, 3 dim blink fast, 4 on, 5 blink, 6 blink fast | 1src [A] + recall |
| Bi-colour | CC 20–27, 36–43 | base red 1, orange 7, yellow 13, green 19; +0/1/2 = dim/blink/fast, +3/4/5 = bright/blink/fast | 1src [A] (hardpush table agrees) |
| RGB | pads, CC 102–109 | palette index 0–127 as velocity / CC value | 2src |

RGB palette: 0 off, 1–3 greys up to white, then groups of four per hue
(`pale, full, dim, dimmer`) starting at 4. "Full" entries per [A]: red 5,
amber 9, yellow 13, lime 17, green 21, spring 25, turquoise 29, cyan 33,
sky 37, ocean 41, blue 45, orchid 49, magenta 53, pink 57. Indices ≥ 60 are
unknown — `pushtest palette` shows all 128.

How RGB LEDs blink/pulse on a Push 1 is unknown (open question).

## Display

4 lines × 68 characters, 7-bit character codes. One SysEx per line (2src):

```
F0 47 7F 15 <18+line> 00 45 00 <68 chars> F7      line 0 = top
```

`45` = payload length 69 = offset byte (`00`) + 68 characters, so partial
writes with another offset/length are probably possible (untested).
Clear a line: `F0 47 7F 15 <1C+line> 00 00 F7` (recall).

Layout: four physical blocks of 17 characters. Eight 8-character cells start
at columns 0, 9, 17, 26, 34, 43, 51, 60 (2src).

Special glyphs [H]: 0 ↑, 1 ↓, 2 ≡, 3/4 line corners, 5 ‖, 6 dashes, 7 folder,
8 split lines, 27 ♭, 28 …, 29 full block, 30 →, 31 ←. `pushtest charset`
shows all 128 codes.

## Settings SysEx

All of the form `F0 47 7F 15 <id> 00 01 <value> F7`.

| id | Meaning | Status |
|---|---|---|
| `62` | Mode: 0 = Live, 1 = User | 1src [H] sends 0 |
| `5C` | Aftertouch: 0 = poly, 1 = channel | 1src [H] |
| `63` | Touch strip mode (raw number) | recall |
| `7A` | Display contrast | recall |
| `7C` | Display brightness | recall |

Others:

- `5D` pad sensitivity / velocity curve: 32 payload bytes, format unknown.
  hardpush has one sniffed example ("sensitivity −9"):
  `F0 47 7F 15 5D 00 20 00 00 06 0D 00 00 07 08 10 00 00 01 04 0C 00 08 00 00 00 01 0D 04 0C 00 20 00 00 00 0E 0A 06 00 F7`
- `64` touch strip LEDs: `F0 47 7F 15 64 00 08 <8 bytes> F7`, 24 LEDs, 3 per
  byte, 2 bits each (recall, needs a host controlled strip mode).
- Identity request `F0 7E 00 06 01 F7` (universal); reply carries the firmware
  version.

## Quirks reported by others

- Flooding the Push causes stuck LEDs or a complete lock-up [A]; both
  projects throttle output (axoloti sends one message per k-rate tick when
  the output buffer is empty, hardpush waits 26 ms around display writes).
  Both went through slow host links; how much throttling direct USB needs is
  to be measured.
- hardpush sends "all notes off" at start-up and reports the last pad LED can
  stick on firmware 1.13.
