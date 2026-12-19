# Guitar Pal

A guitar effect for the phone: microphone (built-in or headset) in, loudspeaker or headphones out. For now
a room reverb and a stereo echo, with a guard against acoustic feedback when playing over the loudspeaker.
It also listens: notes, chords and the beat, shown above the pedal and published on mq-bridge. Later: a
looper that starts and stops by itself.

## Layout

| Path | Role |
|---|---|
| `rust/fx` | The DSP, no devices, no threads: `chain` (gain → high-pass → notches → echo → reverb → limiter), `reverb` (8-line FDN), `delay`, `notch`, `howl` (feedback detection and notch placement), `params` (atomic knobs), `display` (spectrum and waveform for the UI), `listen` (notes, chords, beat at 16 kHz: `pitch`, `chord`, `rhythm`) |
| `rust/guitar_pal` | The app without UI: `audio/` (cpal duplex, device choice), `control` (mq-bridge topics and routes, diagram there), `guard` (feedback guard thread), `listen` (dry mic → 16 kHz chunks), `music` (the mq-bridge middleware that listens), `engine` (`Guitar`), `platform/` (Android vs. desktop) |
| `rust/guitar_godot` | The GDExtension: `GuitarNode`. The only crate that compiles against Godot |
| `godot/` | UI: an effect pedal with one fader per knob (reverb: mix, room, decay, tone, wood; echo: mix, time, repeats; guard strength; volume) above a flower with a loudspeaker that moves with the output (`flower.gdshader`) |

The sound never passes through mq-bridge: microphone → ring → `fx::Chain` → output, inside the audio callbacks.
mq-bridge carries the knob commands (`fx.control`), the guard's reports (`fx.status`), a 16 kHz copy of the
dry microphone (`audio.mic`) and what was heard in it (`music.events`).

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

## License

MIT OR Apache-2.0. See `NOTICE.md` for reused code and dependencies.
