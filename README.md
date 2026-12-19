# Guitar Pal

A guitar effect for the phone: microphone (built-in or headset) in, loudspeaker or headphones out. For now
a room reverb and a stereo echo, with a guard against acoustic feedback when playing over the loudspeaker.
It also listens: notes, chords and the beat, shown above the pedal and published on mq-bridge. And it loops:
named loops (Verse, Chorus, Bridge, ...) on a bar grid, called up by button or by name. What comes next, voice
commands first, is in [docs/ROADMAP.md](docs/ROADMAP.md).

## Layout

| Path | Role |
|---|---|
| `rust/fx` | The DSP, no devices, no threads: `chain` (gain → high-pass → notches → echo → reverb → limiter), `reverb` (8-line FDN), `delay`, `notch`, `howl` (feedback detection and notch placement), `params` (atomic knobs), `display` (spectrum and waveform for the UI), `listen` (notes, chords, beat at 16 kHz: `pitch`, `chord`, `rhythm`), `clock` (the bar grid), `looper` (named loops on it) |
| `rust/guitar_pal` | The app without UI: `audio/` (cpal duplex, device choice), `control` (mq-bridge topics and routes, diagram there), `guard` (feedback guard thread), `listen` (dry mic → 16 kHz chunks), `music` (the mq-bridge middleware that listens), `looper` (slot names, buffers, reports), `voice` (words → commands), `speech` (the voice thread), `vad` (Silero VAD, segmenter), `downloader` (voice models), `engine` (`Guitar`), `platform/` (Android vs. desktop) |
| `rust/guitar_godot` | The GDExtension: `GuitarNode`. The only crate that compiles against Godot |
| `godot/` | UI: an effect pedal with the looper and one fader per knob (reverb: mix, room, decay, tone, wood; echo: mix, time, repeats; guard strength; volume; loop sync) above a flower with a loudspeaker that moves with the output (`flower.gdshader`) |

The sound never passes through mq-bridge: microphone → ring → `fx::Chain` → output, inside the audio callbacks.
mq-bridge carries the knob commands (`fx.control`), the guard's reports (`fx.status`), a 16 kHz copy of the
dry microphone (`audio.mic`), what was heard in it (`music.events`), what the looper did (`loop.status`) and what the voice heard
(`voice.status`).

## Build

```sh
./build.sh test      # all tests; `cd rust && cargo test -p fx` for the DSP only (seconds)
./build.sh demo      # renders build/demo-*.wav from synthetic chords, to listen to
./build.sh godot     # macOS: builds the extension and starts the app
./build.sh install   # Android arm64: builds the APK and installs it over adb
./build.sh log       # Android logcat of the app
```

Own recordings: `cd rust && cargo run --release -p fx --example render -- in.wav out.wav --reverb_mix 0.4 --room 0.7`
(knobs: `fx::params::KNOBS`).

Needs Godot 4.7, and for Android cargo-ndk and the NDK (`ANDROID_NDK_HOME`).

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

Up to 8 loops, each with a name: Intro, Verse, Chorus, Bridge, Solo, Outro, Loop 7, Loop 8. A loop can be
renamed ("Verse 2"). Names are matched regardless of case, with "Strophe" for Verse and "Refrain" for Chorus.
Everything runs on a fixed bar grid.

- **Tempo:** set it, tap it, or take over the heard BPM, together with the meter. It is fixed while any loop
  exists.
- **Recording:** tapping an empty loop records it. When the looper is stopped, a bar of count-in clicks first.
  Tapping it again ends the take on the next bar line. Tapping another empty loop ends the take there and records
  that one.
- **Playing:** tapping a full loop queues it. It takes over on the next bar line, or with "At loop end" once the
  playing loop is through. The loop that plays repeats until another is chosen or Stop. Stop waits for the bar
  line.
- **Rename or clear:** hold a loop button.

The looper records the effect's output in stereo. It keeps the last 30 s in a ring and copies a take out of it, so
a take can begin on a bar line that is already past. Phase 3 needs that for voice commands, which arrive late. The
seams crossfade for 5 ms. "Sync" (`loop_offset_ms`) moves the cut later by the delay from output to guitar and
back to the microphone. Over the loudspeaker (feedback guard on), nothing records while a loop plays, since the
microphone would hear the loop. With headphones it may.

The same commands go to `fx.control` as JSON, slots by name:

| `kind` | Fields |
|---|---|
| `loop` | `action`: `select` (empty: record; recording: end the take; full: play), `record`, `play`, `clear`, `stop`, `reset`; `slot` (not for `stop`, `reset`) |
| `loop_tempo` | `bpm`, `beats_per_bar` |
| `metronome` | `on` |
| `loop_switch` | `at_loop_end` |
| `rename_slot` | `slot`, `name` |

`loop.status` reports `count_in`, `recording`, `recorded` (`bars`), `playing`, `queued`, `stopped` and
`cleared`, all with `slot` (an index into the names), plus `tempo` and `refused` (`why`: empty, busy, tempo,
slot). `Guitar::loop_state` gives the bar, the beat and the countdown for every UI frame.

## Voice

The "Voice" switch lets you speak to the looper, in German or English. The first time it downloads the models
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
