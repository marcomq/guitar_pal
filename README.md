# Guitar Pal

A guitar effect for the phone: microphone (built-in or headset) in, loudspeaker or headphones out. For now
a room reverb and a stereo echo, with a guard against acoustic feedback when playing over the loudspeaker.
Later: pitch and beat detection, and a looper that starts and stops by itself.

## Layout

| Path | Role |
|---|---|
| `rust/fx` | The DSP, no devices, no threads: `chain` (gain → high-pass → notches → echo → reverb → limiter), `reverb` (8-line FDN), `delay`, `notch`, `howl` (feedback detection and notch placement), `params` (atomic knobs), `display` (spectrum and waveform for the UI) |
| `rust/guitar_pal` | The app without UI: `audio/` (cpal duplex, device choice), `control` (mq-bridge topics and routes, diagram there), `guard` (feedback guard thread), `engine` (`Guitar`), `platform/` (Android vs. desktop) |
| `rust/guitar_godot` | The GDExtension: `GuitarNode`. The only crate that compiles against Godot |
| `godot/` | UI: an effect pedal with one fader per knob (reverb: mix, room, decay, tone, wood; echo: mix, time, repeats; guard strength; volume) above a flower with a loudspeaker that moves with the output (`flower.gdshader`) |

The sound never passes through mq-bridge: microphone → ring → `fx::Chain` → output, inside the audio callbacks.
mq-bridge carries the knob commands (`fx.control`) and the guard's reports (`fx.status`).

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

## License

MIT OR Apache-2.0. See `NOTICE.md` for reused code and dependencies.
