# VRS DirectForce Pro and R295: the settings protocol

How a VRS DirectForce Pro base and an R295 rim give and take their settings. VRS does not document
it: this comes from reading a base (`0483:a355`, hardware 4.0, firmware and bootloader 1.27) and a
rim (`0483:a44c`, hardware 3.0, firmware and bootloader 1.9), and from studying how the official
app, VRS One 1.0.15.6, talks to them. The `vrs` plugin uses it (`plugins/vrs/src`: `protocol.rs`,
`profile.rs`, `control.rs`, `base.rs`, `rim.rs`).

The rest of this page is about the base. The rim does the same, with the schema and the settings
[below](#the-r295).

Each part says how sure it is:

- **Confirmed**: seen on the base above.
- **From the app**: how VRS One does it; not seen on a base.

`scripts/vrs-settings-probe.py` reads and prints a base's settings. It only sends the read requests
and refuses the others.

## Transport (confirmed)

HID feature report `0x66`, 512 bytes, on the base's only HID interface (`hidraw`). A request is a
SET_REPORT, its answer the GET_REPORT after it. The answer is given once: another GET_REPORT stalls.
All numbers are little-endian.

| Bytes | Content |
|---|---|
| 0 | `0x66`, the report id |
| 1 | command; the answer repeats it |
| 2 to 5 | session: a random number the program picks, the same from lock to unlock |
| 6 to 7 | payload length |
| 8 to 9 | offset, for a payload longer than one report |
| 10 to 13 | a random number per operation, repeated in the answer |
| 14 to 17 | sequence number, repeated in the answer |
| 18 | 1: the report ends with a CRC |
| 19 to 31 | zero |
| 32 to 507 | payload, padded with zeros (476 bytes at most) |
| 508 to 511 | CRC-32 (the zlib one) of bytes 0 to 507 |

Everything happens between a lock and an unlock. An answer with the program's own session means it
holds the base; the answer to an unlock has session `0xffffffff`. A program that locks must always
unlock, after an error too.

## Commands

| Command | What | Payload | Known from |
|---|---|---|---|
| `0x00` | lock | none | confirmed |
| `0x01` | unlock | none | confirmed |
| `0x02` | read the header | answer: `SettingsHeader` | confirmed |
| `0x04` | read a profile | `SettingsProfileHeader` with its number; answer: `SettingsProfile` | confirmed |
| `0x07` | read the versions | answer: `DeviceVersions` | confirmed |
| `0x0e` | read the schema | none, one request per offset until a payload is not full | confirmed |
| `0x06` | apply a profile, not saved | the whole `SettingsProfile` | confirmed |
| `0x1a` | discard what was applied and not saved | `SettingsProfileHeader` with the profile's number | confirmed |
| `0x15` | read the calibration header | not studied | from the app |
| `0x17` | read a calibration profile | answer: the schema's `Calibration` | from the app |
| `0x03` | write the header: how many profiles, and which one is active | `SettingsHeader` | confirmed |
| `0x05` | keep a profile; the last one makes the base write its memory | `SettingsProfile` | confirmed |
| `0x09`, `0x0d` | stop, save a calibration | not studied | from the app |
| `0x16`, `0x18` | write the calibration header, a calibration profile | not studied | from the app |
| `0x0f` | the schema's `Commands`: on a base **a constant force**, a soft end stop; on the R295 its LEDs, [below](#the-leds) | `Commands` | from the app; the LEDs confirmed |
| `0x10` | **factory reset** | not studied | from the app |
| `0x11` | **enter the bootloader**, for a firmware update | not studied | from the app |
| `0x1b` | the schema's `TorqueLimitOperations` | not studied | from the app |

Code that talks to a base should list the commands it may send, as the probe and the plugin do, and
never include `0x0f`, `0x10`, `0x11` or `0x1b`: they move the motor, erase the settings, stop the
base from working as a wheel, or change its torque limit, which VRS unlocks with a code. The plugin
sends `0x0f` only to a device that it opened by the product id of the R295.

Applying and discarding were tried on the active profile, with its damping one higher: read again,
the profile had the new damping and nothing else changed; after the discard it was as before. The
header was not written.

Choosing another profile was tried without saving: `0x03` with only `current_profile` changed, then
`0x06` with that profile as it was. The header read back had the new number and the profiles did not
change. The same the other way gave back the header of before.

To choose another profile, the app changes `current_profile` in the header. To add one, it adds 1 to
`num_profiles`, unless that is `max_num_profiles`, and makes the new last profile from the active
one, with its own number and the name "Profile" and that number. It changes nothing else in the
header. Then it applies or saves everything, as follows.

The app locks, writes the header, writes every profile from the first to the last with `0x06` or
`0x05`, then unlocks. It applies a change with `0x06` while the user tries it and saves it with
`0x05`. After writing a calibration it sends one `0x05` more, with the last profile, and calls that
a flash flush.

The base writes its memory when it gets the last profile (number `num_profiles` less 1) with `0x05`.
Confirmed with 7 profiles, number 4 active and its damping one higher: sent alone, it was lost when
the base was switched off; followed by the last profile, as the base had it, it was kept and no
other profile changed. The header does not have to be written.

Adding a profile was tried with the same base: `0x03` with 8 profiles and number 7 active, `0x06`
with the new profile, then one `0x05` with it, since it is the active and the last one. After the
base was switched off and on, it had the 8 profiles, the new one as sent and active, and the other 7
as before. So the write of the memory keeps the header too.

## The base describes itself (confirmed)

Payloads are Protocol Buffers messages. The base holds the source of its own schema, a gzip file
named `SimWheelBase.proto`, with every setting's name, number, type and range. The app builds the
messages from it instead of knowing them, so a firmware with other settings needs no new code.

The schema imports `SimSettings.proto`, which only the app has:

| Message | Fields (number) |
|---|---|
| `SettingsHeader` | `num_profiles` (1), `current_profile` (2), `max_num_profiles` (3), `settings_version` (4), `config_byte_a` (5), `epoch` (6) |
| `SettingsProfileHeader` | `profile_number` (1), `profile_name` (2) |
| `DeviceVersions` | `hardware_rev` (1), `firmware_rev` (2), `bootloader_rev` (3), each a `major` (1) and a `minor` (2); `build_info` (4): `hash` (1), `build_date` (2) |

The base takes up to 100 profiles. A number past the last profile answers with the default values,
the name "Default" and no number, not with an error: read `num_profiles` first. Profile 0 is named
"Default" too, and also leaves its number out. SimRig takes an answer with another number than the
one it asked for as a profile that was never written. What a base answers for one that it counts
already and did not get is not known.

The app cuts a profile name to 15 bytes before it sends it (from the app). The base does not take a
longer one as it is: a new profile with a name of 19 bytes was not the same when read back, and with
a name of 13 it was.

## Settings (confirmed on firmware 1.27)

The 28 settings of a profile. The last column is where each is in SimRig (architecture §3.2);
"custom" is a setting of the plugin. The values read from a base are the ones VRS One shows for the
same profile.

| Number | Setting | Values | In SimRig |
|---|---|---|---|
| 3 | `rotationDegrees` | 180 to 2160 | `rotation`, and the angle's real range |
| 6 | `ffbForce` | 0 to 100 % of the torque limit | `ffb_strength` |
| 7 | `smoothing` | 0 to 10: none, legacy 1 to 4, responsive 1 and 2, optimal, soft 1 to 3 | custom |
| 8 | `damping` | 0 to 100 | `natural_damper` |
| 9 | `friction` | 0 to 100 | `natural_friction` |
| 10 | `inertia` | 0 to 100 | `natural_inertia` |
| 11 | `spring` | 0 to 100 | custom: a centering spring of the base, not the strength of the games' |
| 12 to 15 | `dampingOverride`, `frictionOverride`, `inertiaOverride`, `springOverride` | device only, game only, both | custom |
| 16 | `smoothingType` | none, legacy 1 to 4, six rate adaptive ones | none: never in a profile here |
| 17 | `staticForceReduction` | 0 to 70 | custom |
| 18 | `nonLinearity` | 0 to 10 | custom |
| 19 | `slewRate` | performance, balanced, quiet, performance plus | custom |
| 20 | `endStopMaxForce` | 0 to 100 | custom |
| 21 | `endStopStiffness` | 1 to 5 | custom |
| 22 | `softEndStopDegrees` | 180 to 2160 | custom |
| 23 | `isSoftEndStopEnabled` | yes or no | custom |
| 24 | `torqueUpperBound` | 0 to 20 Nm | information only: the current torque limit |
| 30 | `filterMode` | legacy, basic, advanced | custom |
| 31 | `motorSlewRate` | 30 to 100 | custom |
| 32 | `softwareSlewRate` | 1 to 100 | custom |
| 33 | `predictionLevel` | 0 to 100 | custom |
| 34 | `predictionPeakDamp` | 0 to 100 | custom |
| 35 | `stepBandStartFreq` | 5 to 1000 Hz | custom; 1000 turns it off |
| 36 | `stepBandDamping` | 0 to 40 dB | custom |
| 37 | `LowPassCutoffFreq` | 5 to 1000 Hz | custom; 1000 turns it off |

The base makes `softEndStopDegrees` as narrow as `rotationDegrees` when a profile has it wider, and
does not widen it again with the rotation: a program that lowers the rotation for a moment has to
send both back.

The schema's `Calibration` has one setting, `centerOffset` (2).

Which settings a `filterMode` uses, from the app, which hides the others: `smoothing` and `slewRate`
only in the legacy mode, 31 to 37 only in the advanced one, none of them in the basic one, and
`smoothingType` never.

## Not known yet

- What the base does with a name longer than 15 bytes: whether it cuts the name or ignores the whole
  profile.
- Whether a profile written with some settings missing keeps their values or resets them. Until that
  is known, read the whole profile, change it and write it back whole.
- What the header's `config_byte_a` means.
- The vendor bytes of the live report `0x01`, sent 1000 times a second: bytes 6 to 9 count
  milliseconds, the rest is not decoded.
- Older firmware. The app also has an older way, on reports `0x64` and `0x65`.

## The R295

Report `0x66` is there too, and the lock, the reads and `0x06` work as on the base (confirmed). The
app reads no settings from a firmware older than 1.9. A new rim has one profile of at most 100,
named "Default". A number past the last profile answers as on the base. The schema is a file named
`SimButtonPlate.proto`. Its settings (confirmed on firmware 1.9):

| Number | Setting | Values | In SimRig |
|---|---|---|---|
| 2, 4 | `xTopDeadzone`, `xBottomDeadzone` | 5 to 49 | custom: the left clutch paddle |
| 3, 5 | `yTopDeadzone`, `yBottomDeadzone` | 5 to 49 | custom: the right clutch paddle |
| 6 | `analogInputMode` | dual clutch, throttle and brake | `analog_paddle_mode` |
| 7 | `masterClutch` | left, right | custom |
| 8 | `clutchBitePoint` | 0 to 100, float | custom; only the dual clutch uses it |
| 9, 10, 16 | `rotarySwitchModeLeft`, `rotarySwitchModeRight`, `rotarySwitchModeCenter` | encoder, 12 positions, 12 positions pulsed | custom |
| 11 | `encoderPulseWidth` | 22.5, 30, 60, 90, 120, 150, 180, 210 ms | custom |
| 12 | `shiftersAttackPoint` | 0 to 100, float | custom |
| 13 | `shiftersHysteresis` | 10 to 40, float | custom |
| 14 | `ledBrightness` | 0 to 100; the LEDs ignore it, and the app hides it | none |
| 15 | `configByte` | not known; the app hides it | none |
| 17 | `AltKey1` | 0 for off, 2 to 6 | custom |
| 18 | `AltKey2` | 0 for off, 7 to 11 | custom |

What they do is in the manual of the rim, but for the alt keys: the app says that a button held
changes what the others give, for up to 128 inputs. The app rounds the three floats to whole
numbers.

The rim keeps the attack point half the hysteresis away from 0 and from 100: with a hysteresis of
40, an attack point of 0 was 20 when read back, and one of 100 was 80.

The schema also has the clutch and shifter calibration, and counters of how much each control was
used. SimRig has tried none of them.

Adding a profile works as on the base. Confirmed with a rim that had one profile: `0x03` with 2
profiles and number 1 active, `0x06` with the new profile, then one `0x05` with it. After the rim
was unplugged and plugged in again, both profiles and the header were as sent, and the first one had
not changed.

The schema gives 0 to 25 for both alt keys, but the rim keeps 0 when it gets another number than
those in the table (each one tried). A number is the one of the button in the manual less 1: the
five push buttons on the left for the first key, those on the right for the second. Confirmed by
pressing each of the ten while it was the alt button. While an alt button is held, it gives no input
itself, the input of a rotary's position goes off, and the other buttons give other inputs
(confirmed for the first 80, which are all that Linux passes on).

Not known: what `configByte` means.

### The LEDs

The app colors the LEDs with one command, `0x0f` with the field `set_leds_all` (number 1) of the
schema's `Commands`: 180 bytes, for 60 LEDs. Confirmed on a rim with firmware 1.9:

| LEDs | Where |
|---|---|
| 0 to 9 | the push buttons, L1 to L5 and then R1 to R5 |
| 10 to 19 | the rev bar (from the app) |
| 20 to 23 | the side lights (from the app) |
| 24 to 35 | the left rotary |
| 36 to 47 | the right rotary |
| 48 to 59 | the center rotary |

- Each LED takes three bytes: green, red, blue.
- The rim does not answer the command: to read an answer fails with a stall. The next command works.
- The command needs the lock in the app. SimRig takes it too, and has not tried without it.
- The rim forgets the colors without power, and starts with its own again. No command that reads them
  is known.
- The LEDs do not use `ledBrightness`: with 0 saved in the active profile, all of them stayed lit,
  also after the rim was unplugged and plugged in again. The app has a brightness of its own, 50% at
  first: it sends each byte as `(level * percent + 50) / 100`. At 1% the buttons look dark.

The schema also has a field for a part of the LEDs: `set_leds_rev` (2), `set_leds_blinkers` (3),
`set_leds_bar` (4), `set_leds_buttons` (5) and `set_leds_switches` (6). The app does not use them.
With 30 bytes in `set_leds_buttons`, and then 108 in `set_leds_switches`, the rim did not have the
colors sent.

The app keeps the colors of a rim in a file, and its `assets/profiles/R295-LEDs/Default.vprfc` has
those it starts with.

## The pedals

The pedals (`0483:a3be`) have the same report, and the app reads them with the same code. From the
app, their settings need firmware 1.12, and they keep in their calibration which port is the clutch,
the brake and the throttle (`clutch_channel`, `brake_channel`, `throttle_channel`). SimRig has not
read them.
