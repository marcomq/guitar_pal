# Guitar Pal

An Android and macOS guitar looper with reverb, echo and a display for notes, chords and tempo.

## First session

1. Build with the [commands below](#build). Allow microphone access for recording. Start at low volume.
2. Tap **Record**, play a repeating phrase, then tap **Done**. Listen to the detected loop and choose
   another length if needed. Hold a part, or tap **Edit**, to rename or trim it or to change the tempo. Arrange parts in **Song**.
3. To get a part or the song onto a computer, export it as a WAV file: hold the part, or open **Songs**.

No account or network is required.

### When the guitar itself is heard

The loops are always heard, with their reverb and echo. The microphone is heard only with **Hear the guitar live
(headphones)** in the settings, which is off by default:

| Output | Switch off | Switch on |
|---|---|---|
| Headphones | silent | the guitar with the effects |
| Loudspeaker of the phone | silent | silent, it would howl |
| Unknown (macOS and other computers) | silent | the guitar with the effects |

On a computer the app can't tell headphones from loudspeakers: with the switch on and loudspeakers it can howl.
On the phone, the microphone may reach the loudspeaker for up to two seconds after the headphones are unplugged.

## Layout

| Component | Responsibility |
|---|---|
| `rust/fx` | DSP, analysis, sample clock and loop processing. No device or network access. |
| `rust/song_parts` | Finds the parts of a song file: a library for the import, and a command line tool that also marks them in Ableton Live Sets. Also holds the chord and onset detection that `fx` uses. |
| `rust/guitar_pal` | Device audio, recording, song storage, mq-bridge routes. |
| `rust/guitar_godot` | Godot extension. Exposes controls and events. |
| `godot/` | Pedal, part buttons, settings and arrangements, analyzer and dial. |

The audio callbacks run the microphone through the clean stage, looper and effects. Local
mq-bridge topics carry controls, reports and a separate microphone copy for analysis.

## Build

```sh
./build.sh test      # all tests; `cd rust && cargo test -p fx` for the DSP only (seconds)
./build.sh test-ui   # the screens only: dialogs fit a phone, buttons work (seconds, needs Godot)
./build.sh test-app  # the whole app without a window: presses every control and measures the sound (needs Godot)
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
For manual timing choose a fixed tempo and meter in settings. A new part always takes the tempo of the parts there are;
to play them all faster or slower, see [the metronome](#tuner-and-metronome).
**Done** automatically cuts the take and starts playback. Use **Trim…** to adjust the first and last
bar of the latest take. **Apply and play** auditions the new range, and the suggested cut can be restored.
**Undo** takes back the last deleted part, retake or trim, one step; pressing it again after a retake or
trim returns the newer version. Without one of these, it takes the newest layer off. It is forgotten when another song is opened or the app is closed.
Hold a part to set its volume or to export it as WAV; **Songs** exports the whole song in its order.
In **Songs**, ✕ next to a saved song deletes it for good, after a question; the parts in the looper stay.
**Fade out on Stop** in the settings lets a loop fade away instead of stopping at once.
A part can be recorded for up to 10 minutes; **Longest recording** in the settings changes that to 1-30 minutes.
Of a longer take, only the end is kept. The looper keeps the clean stereo input in a ring of that length, 23 MB a
minute at 48 kHz. Loop seams crossfade over 5 ms.
Over the loudspeaker, recording over a playing loop is restricted to avoid recording the speaker again.

### Layers

**+ Layer** records what you play over the part that plays, from the tap until **■ Done**. Each pass adds to the
layer, and you hear it from the next pass on. A layer also ends when another part comes, on Stop, and when the
headphones go. A part holds up to eight layers, 23 MB per minute of loop each. **Undo** takes them off one by one,
**↷** puts them back; a new layer replaces the ones taken off. A part with layers can't be trimmed.
Exported and saved songs hold the layers mixed in: after opening one, they no longer come off.

Layers need headphones: over the loudspeaker the microphone would record the loop again. A computer can't tell
whether headphones are connected, so there it is up to you. The first **+ Layer** asks to measure the headphone
delay if it isn't known; without it, layers from Bluetooth headphones come late.

### Sound delay

Headphones play late; Bluetooth ones by a few hundred ms. **Measure the sound delay** plays five short tones
while you hold one earphone to the microphone (over the loudspeaker: just keep quiet), and finds how late they arrive (up to 1 s). The app asks for it
when headphones without a value are connected, and for the loudspeaker while the metronome is on, and keeps the value for each pair of output and microphone;
**Measure …** in the settings does it again. Tones not heard clearly give no value. Layers and what is recorded
after a count-in are moved by it.

### Tuner and metronome

**Tuner** finds the string you play (standard tuning, E A D G B E) and shows how many cents it is off; green is
within 5 cents.

**Metronome** clicks at the tempo set with − and +, or with **Tap**, and shows the beats as dots. The first part
recorded with it takes its tempo; after that it
starts at the tempo of the parts. While nothing plays you can still set it to practise; as soon as a part plays or is
recorded, it goes back to theirs. **Play the parts at … BPM** takes all parts along to the tempo set, at the same
pitch, from half to double the tempo they were recorded at; layers become part of their loop, and Undo starts anew. As
long as the app stays open, going back brings the original recording back. Over the loudspeaker the click is silent while
the microphone records, so it is never in the recording, and the dots go on. With headphones it stays audible.
The effects and the volume leave the click as it is.

Play along, and each beat's dot shows whether you are in time: green within 20 ms, yellow-green a little late,
yellow late (over 45 ms), brown a little early, orange early. What you play between the beats is not judged. This
needs the sound delay measured once, and over the loudspeaker it pauses while a loop plays.

### Microphone

**Microphone** in the settings (⚙) lists the connected microphones. On Android these are the built-in one, the one at
the back of the phone, USB and headset; on a computer the system's default and every input by name. With more than
one, **Mic: …** under the title goes on to the next. A headset's microphone is not used unless chosen. On Android,
Bluetooth microphones are left out, as they come only in call quality.

The same commands go to `fx.control` as JSON, slots by name:

| `kind` | Fields |
|---|---|
| `loop` | `action`: `record` (again: end the take), `play`, `clear`, `stop`, `reset`; `slot` (not for `stop`, `reset`) |
| `undo` | none; takes back the last delete, retake or trim, else the newest layer |
| `redo` | none; puts the layer back |
| `layer` | none; records over the part that plays, again: done |
| `metronome` | `on` |
| `tempo` | `bpm`, `beats_per_bar`; refused while there are parts |
| `retime` | `bpm`; all parts at another tempo and the same pitch, while nothing plays |
| `part_volume` | `slot`, `gain` (1 = as recorded) |
| `stop_fade` | `seconds`; 0 stops at once |

`loop.status` reports `count_in`, `recording`, `recorded` (`bars`), `playing`, `queued`, `stopped`,
`cleared`, `restored` (`bars`) and `layers` (`layers`), all with `slot` (an index into the names), plus `tempo`,
`retiming`, `retimed` (`bpm`) and `refused` (`why`: empty, busy, tempo, range, slot, speaker). `Guitar::loop_state` gives the bar and the beat for every UI frame.

### Pedal

Bluetooth pedals and page turners act as keyboards. By default Page Down records and ends the take,
Page Up plays and stops the song, → plays the next part, and ← starts and ends a layer. The settings change the keys.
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
a remote script. The set must have one tempo all the way. If the song doesn't begin at the start of the arrangement,
`--at` says at which second. The locators follow the recording, not the bar lines of the Live Set. A recording that
is itself a clip in the arrangement is refused when it is warped to another tempo; export the song from Live first.

## License

MIT OR Apache-2.0. See `NOTICE.md` for reused code and dependencies.
