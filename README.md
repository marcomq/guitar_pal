# Guitar Pal

An Android and macOS guitar looper with reverb, echo, feedback protection and a display for notes,
chords and tempo. Play locally, record on your phone and let the Mac play the finished parts, or
control Ableton Live from either device. Everything below works by touch or mouse with voice off.

## First session

1. Build with the [commands below](#build). Allow microphone access for recording. Start at low volume.
2. Tap **Record**, play a repeating phrase, then tap **Done**. Listen to the detected loop and choose
   another length if needed. Hold a part to rename it. Arrange parts in **Song**.
3. For standalone use, leave **DAW** closed. No account or network is required for local effects,
   recording, playback or saved songs.

## Record on the phone and play on the Mac

1. Open Guitar Pal on both devices on the same trusted Wi-Fi. On the Mac open **DAW → Devices**,
   check the displayed Wi-Fi IPv4 address and choose **Pair phone**.
2. On Android open **DAW → Scan QR**. Alternatively copy the complete invitation from the Mac,
   paste it into the phone's invitation field and choose **Connect**. Camera access is optional.
3. Wait for **Connected to Mac**, then enable **Record here · play on Mac** on the phone.
   Start with empty loopers. Record a first part on the phone and wait for playback on the Mac.
4. Tap **Record** during playback to start the next part on the grid. Tap **Done** to finish it.
   The Mac keeps playing while the new part transfers, then switches on a bar boundary.
   The phone's output is muted. Its microphone can still pick up the Mac speakers. A close mic,
   a guitar interface or headphones help keep the next take clean.

The phone keeps the original part. The Mac receives clean stereo audio, including the loop seam,
and applies its own effects. If the matching slot is occupied, the Mac uses a free slot.
If the Mac is full or the existing parts use a different tempo or meter, the phone keeps the take.
To retry, select the phone slot under **Shared looper** and tap **Send**.
Use **Rename** for the current part or hold any part to rename it. Renames made on the
phone in shared mode also update its transferred copy on the Mac. Recording a part again or trimming it
updates the same copy. Deleting the part on the phone removes its matching copy from the open Mac session.
Tap a part on the phone to play it on the Mac. Guitar Pal sends the part again if the Mac
no longer has a matching copy. **Play Mac slot** plays a part already on the Mac.
The adjacent **Stop** controls the Mac looper independently of Live.
**Stop** also cancels unfinished and queued loop transfers. Use **Send** to retry a part.
Stopping Ableton leaves loop transfers running.

If Wi-Fi drops, the Mac can keep playing transferred parts. New recordings stay on the phone.
Turn off shared playback to hear them locally. The phone reconnects to its saved address, also when the app starts, unless you chose **Disconnect**. Once the Mac
is found, the phone asks whether to record here and play on the Mac. **DAW ●** means connected.
Pair again after an address change. **Disconnect** ends the current connection and stops hosting
on the Mac. **Forget paired device** deletes the local pairing and device keys. To revoke access
on the Mac, use **Forget paired device** there.

### Network and privacy

On connection, versions that advertise session sync exchange the parts in both open loopers.
On the phone, **Songs** lists the received **Mac session** copies. On the Mac, **Songs** lists
the received **Phone session** copies. Open one to play or edit it locally.
Each distinct snapshot retains its own tempo, meter and part names. Reconnecting with unchanged
audio and names reuses the saved copy. Sync leaves the open looper and existing songs intact.
To exchange the current takes again without reconnecting, use **Sync current sessions** on the
phone. Playback position, custom song order and the rest of the saved song library stay local.

The device protocol starts at **1.0**. Devices must share a major version and use the lower
supported minor version. A command runs only if it exists in the version used for that request.
Update older, unversioned builds on both devices. Saved pairings can reconnect after both apps
are updated. Generate a fresh QR code for a new pairing.

The Mac runs the listener inside the app. Pairing generates CURVE keys on each device. The QR
invitation contains the Mac address, public key and a single-use secret valid for two minutes.
Treat it as private. Pairing uses TCP 50052. Normal operation uses TCP 50051 with a single
allowed phone public key. Keep these ports on your LAN. If pairing fails, check the selected
address, macOS firewall and Wi-Fi client isolation. Allow local network access when prompted.

The standard Android export enables Internet access. For an offline APK, uncheck **Internet**
in the Android export preset before building and restore the setting afterwards. Android grants
this manifest permission at install time. Offline builds cannot pair or fetch new voice models.
DAW control on the Mac works with device sharing off.

## Ableton Live on macOS

1. Install [AbletonOSC](https://github.com/ideoforms/AbletonOSC) for Live 11 or later under
   `~/Music/Ableton/User Library/Remote Scripts/AbletonOSC`. Restart Live and select **AbletonOSC**
   as a Control Surface in Live's MIDI settings.
2. In Guitar Pal on the Mac, open **DAW** and enable **AbletonOSC on this Mac**. Check the tempo
   and transport status. If no status appears, check the Live script and UDP ports 11000 and 11001.
   Guitar Pal uses loopback. AbletonOSC is a separate UDP listener, so restrict outside access to it.
3. In Live's Session View, choose an input, arm an audio track and leave an empty clip slot.
   Enter its track number (starting at 1) and a song name in Guitar Pal. **New take** fires the first
   available slot. Allow for Live's launch quantization. **Stop** stops Live's transport.
4. Repeat for clips such as `Blues – Take 01` and `Blues – Take 02`. Numbering is per song name
   and track. Save the Live Set in Live. The same controls are available on a paired phone.

Live records its own selected input. Sending a loop to the Mac plays it in Guitar Pal.
Live audio streaming, Ableton Link, other DAW adapters and MIDI foot control are
[future work](docs/ROADMAP.md).

## Layout

| Component | Responsibility |
|---|---|
| `rust/fx` | DSP, analysis, sample clock and loop processing. No device or network access. |
| `rust/song_parts` | Finds the parts of a song file: a library for the import, and a command line tool that also marks them in Ableton Live Sets. Also holds the chord and onset detection that `fx` uses. |
| `rust/guitar_pal` | Device audio, recording, song storage, mq-bridge routes, optional speech, remote sessions and the AbletonOSC adapter. |
| `rust/guitar_godot` | Godot extension. Exposes controls and events and keeps the remote session independent of audio restarts. |
| `godot/` | Pedal, part buttons, settings and arrangements, analyzer, dial and DAW dialog. |

The audio callbacks run the microphone through the clean stage, looper and effects. Local
mq-bridge topics carry controls, reports and a separate microphone copy for analysis.
Device communication uses mq-bridge's `zeromq-omq` backend with CURVE and REQ/REP.
Transfers use acknowledged 256 KiB blocks outside the audio callbacks. The phone estimates
the Mac's bar phase between takes using status replies. This is approximate Wi-Fi timing.

## Build

```sh
./build.sh test      # all tests; `cd rust && cargo test -p fx` for the DSP only (seconds)
./build.sh test-ui   # the screens only: dialogs fit a phone, buttons work (seconds, needs Godot)
./build.sh demo      # renders build/demo-*.wav from synthetic chords, to listen to
./build.sh godot     # macOS: builds the extension and starts the app
./build.sh desktop   # packs the app for this computer in build/: macOS arm64, Linux or Windows x86_64 (Git Bash)
./build.sh install   # Android arm64: builds the APK and installs it over adb
./build.sh log       # Android logcat of the app
```

Own recordings: `cd rust && cargo run --release -p fx --example render -- in.wav out.wav --reverb_mix 0.4 --room 0.7`
(knobs: `fx::params::KNOBS`).

Needs Godot 4.7, its export templates for `desktop` and `install`, and for Android cargo-ndk and the NDK
(`ANDROID_NDK_HOME`). Linux also needs `libasound2-dev`.

### Releases

The GitHub workflow **Release** builds the Android, Linux, Windows and macOS apps. Started by hand, it keeps them
as artifacts of the run; a tag `v<version>` that matches `rust/Cargo.toml` publishes them as a release. It also
checks that the extension compiles for iOS; there is no iOS app yet. The APK is signed with the repository secrets
`ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_ALIAS` and `ANDROID_KEYSTORE_PASSWORD`.

The macOS app is not notarized. After unpacking a download, run
`xattr -dr com.apple.quarantine "Guitar Pal.app"` once. On Linux and Windows, keep the library next to the program.
Hosting a paired phone and Ableton Live control work only on macOS.

## Feedback guard

Over the loudspeaker, the guard looks at the microphone every 10 ms, from 70 Hz to 16 kHz. A spectral peak that
is far above the mean, has no harmonics (a guitar note always has them; a howl that clips the microphone may
have odd ones, but no 2nd) and stays or grows at its frequency gets a narrow
notch, deepened in 3 dB steps. After some quiet seconds the notch flattens out to a rest it keeps, since the
room's feedback frequencies come back. If a howl goes on at full depth, the output is pulled down for a moment.
The "Guard" fader (`guard_strength`) sets how hard it works: at 0 late, shallow notches (3-12 dB) that go
away again; at 1 detection after 80 ms, notches of 12-30 dB that keep 60 % of their depth. With headphones the guard is off. A notch system wins only a few dB before feedback;
the distance between phone and guitar still matters most.

## Listening

A thread brings a dry copy of the microphone to 16 kHz and puts it on `audio.mic` in chunks of 64 ms, as
mq-bridge-onnx reads audio: float32 PCM with `tensor_dtype`, `tensor_shape` and `audio_sample_rate`. The route
`music` takes them to `music.events` through the middleware `music` (`guitar_pal::music`), which sends JSON
instead of audio:

| `kind` | Fields |
|---|---|
| `onset` | `at` (s since the route's first chunk) |
| `note`, `note_off` | `midi` (69 = A4), `name` ("E2"), `freq`, `cents` off the tempered pitch |
| `chord` | `name` ("Am", "G7", "E5"), `root` (0 = C), `quality`, `score`; all `null` when no chord sounds any more |
| `beat`, `beat_off` | `bpm`; `beat_off` when nothing was struck for 4 s or the tempo is gone |
| `frame` | every 64 ms with `frames: true`: `level_db`, `freq`, `clarity`, `chroma` (12 values, C first), `flux`, `bpm` |

Notes: YIN on a low-passed frame of 64 ms; a note needs its fundamental, else it is taken for a chord (D3 A3 D4
F#4 are harmonics 2 to 5 of D2). Chords: the spectral peaks folded onto 12 pitch classes, matched against
templates that include each note's first harmonics (major, minor, 7, maj7, m7, 5, dim, sus4), with a bonus
for the bass note; a chord changes only with a new strum. Rhythm: spectral-flux onsets, the tempo from the
flux's autocorrelation over 6 s (prior around 120 BPM), the beat's phase from where the flux lines up with it.
After a strum, notes wait 64 ms and chords 256 ms, until their frame holds only the new sound.

## Looper

Up to eight named parts share a bar grid. The first automatic recording establishes the tempo.
For manual timing choose a fixed tempo and meter in settings. The tempo stays fixed while parts exist.
**Done** automatically cuts the take and starts playback. Use **Trim…** to adjust the first and last
bar of the latest take. **Apply and play** auditions the new range, and the suggested cut can be restored.
**Undo** takes back the last deleted part, retake or trim, one step; pressing it again after a retake or
trim returns the newer version. It is forgotten when another song is opened or the app is closed.
Hold a part to set its volume or to export it as WAV; **Songs** exports the whole song in its order.
In **Songs**, ✕ next to a saved song deletes it for good, after a question; the parts in the looper stay.
**Fade out on Stop** in the settings lets a loop fade away instead of stopping at once.
A part can be recorded for up to 10 minutes; **Longest recording** in the settings changes that to 1-30 minutes.
Of a longer take, only the end is kept. The looper keeps the clean stereo input in a ring of that length, 23 MB a
minute at 48 kHz. Loop seams crossfade over 5 ms.
The Sync control compensates for monitoring latency. In standalone speaker mode, recording over
a playing loop is restricted to avoid recording the speaker again.

The same commands go to `fx.control` as JSON, slots by name:

| `kind` | Fields |
|---|---|
| `loop` | `action`: `select` (empty: record; recording: end the take; full: play), `record`, `play`, `clear`, `stop`, `reset`; `slot` (not for `stop`, `reset`) |
| `loop_tempo` | `bpm`, `beats_per_bar` |
| `undo` | none; takes back the last delete, retake or trim |
| `metronome` | `on` |
| `loop_switch` | `at_loop_end` |
| `rename_slot` | `slot`, `name` |
| `part_volume` | `slot`, `gain` (1 = as recorded) |
| `stop_fade` | `seconds`; 0 stops at once |

`loop.status` reports `count_in`, `recording`, `recorded` (`bars`), `playing`, `queued`, `stopped`,
`cleared` and `restored` (`bars`), all with `slot` (an index into the names), plus `tempo` and `refused` (`why`: empty, busy, tempo,
slot). `Guitar::loop_state` gives the bar, the beat and the countdown for every UI frame.

### Pedal

Bluetooth pedals and page turners act as keyboards. By default Page Down records and ends the take,
Page Up plays and stops the song, and → plays the next part. The settings change the keys.
Tested with simulated key presses, not yet with a real pedal.

### Import a song

**Songs → Import a song** opens a WAV or MP3 file of up to 12 minutes, finds its beat and its sections and
shows them before anything is saved. The names (verse, chorus, bridge, ...) are guesses: ▶ plays a section,
a tap renames it, renames all that sound like it, or joins it with the next. The song becomes loops, shown
and used like recorded parts:

- **As one song** makes a single loop of everything.
- **As parts** makes a loop of every different section and an arrangement of their order, up to eight parts
  of any length. When there are more, neighbouring sections that come only once are joined; the dialog says
  why when a song still doesn't fit.

The song needs a steady beat, in the meter chosen in the settings. The detection has been measured with
synthetic songs and one real recording. When a voice is louder than the band, verses may not be recognised as
the same part.

### Song parts on the command line

`song_parts` finds the same parts without the app, as a table or with `--json` for other programs:

```sh
cd rust && cargo install --path song_parts
song_parts "My Song.mp3"
song_parts "My Song.mp3" --als "My Song.als"
```

`--als` writes `My Song parts.als` beside the Live Set: a copy with a locator where each part begins, for
recording a part again or over it. The set itself is not changed. It needs neither Max for Live nor
AbletonOSC. The set must have one tempo all the way. If the song doesn't begin at the start of the arrangement,
`--at` says at which second. The locators follow the recording, not the bar lines of the Live Set. A recording that
is itself a clip in the arrangement is refused when it is warped to another tempo; export the song from Live first.

## Voice

Build the extension with the optional `voice` feature to enable the "Voice" switch. It lets you speak to the looper, in German or English. The first time it downloads the models
into the app's data folder (`OS.get_user_data_dir()/models`, about 700 MB): Silero VAD (MIT) and NVIDIA's
Parakeet TDT 0.6B v3, int8 (CC-BY-4.0). Each file is checked by sha256. Silero finds where speech starts and
ends. Parakeet turns the speech into text through mq-bridge-onnx (`transcribe`), and `voice::Grammar` turns
the text into the same commands as the buttons, on `fx.control`. A command acts once you have been silent
for 0.5 s, plus the transcription (about 0.1 s for a short command on an M1). Parakeet takes about 840 MB of RAM.

What it understands:
- A slot's name works like tapping its button: "Chorus", "Strophe", "Verse 2".
- With a word for what to do: "Verse aufnehmen" / "record verse", "Chorus spielen" / "play chorus", "Bridge
  löschen" / "clear bridge".
- Without a name: "Stop", "Start" / "Play" (plays the last loop), "Alles löschen" / "clear all".
- "Metronom" / "metronome" (and "aus" / "off").
- Tempo and meter: "130 BPM", "Tempo hundertzwanzig", "3/4", "drei viertel", "Walzer". These only apply while
  no loop is recorded, like the tempo box.
- Genre and key ("Blues in B-Dur") are understood but not used yet; the accompaniment (phase 4) will use them.

With the switch *Only after "Pal"* on, only what follows "Pal" counts, e.g. "Pal, Chorus". This stops talk or singing
from triggering commands. It is off by default. Headphones help: over the loudspeaker, the guitar is louder
than your voice.

`voice.status` reports `downloading` (`Guitar::voice_progress` gives the bytes), `ready`, `heard` (`text`,
`understood`) and `failed` (`message`).

## License

MIT OR Apache-2.0. See `NOTICE.md` for reused code and dependencies.
