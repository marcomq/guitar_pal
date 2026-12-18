# Guitar Pal

A guitar effect for the phone: microphone (built-in or headset) in, loudspeaker or headphones out. For now
a room reverb and a stereo echo, with a guard against acoustic feedback when playing over the loudspeaker.
Later: pitch and beat detection, and a looper that starts and stops by itself.

## Layout

| Path | Role |
|---|---|
| `rust/fx` | The DSP, no devices, no threads: `chain` (gain → high-pass → notches → echo → reverb → limiter), `reverb` (8-line FDN), `delay`, `notch`, `howl` (feedback detection and notch placement), `params` (atomic knobs) |
| `rust/guitar_pal` | The app without UI: `audio/` (cpal duplex, device choice), `control` (mq-bridge topics and routes, diagram there), `guard` (feedback guard thread), `engine` (`Guitar`), `platform/` (Android vs. desktop) |
| `rust/guitar_godot` | The GDExtension: `GuitarNode`. The only crate that compiles against Godot |
| `godot/` | UI: sliders for the knobs, status line |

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

Over the loudspeaker, the guard looks at the microphone every 10 ms. A spectral peak that is far above the
mean, has no harmonics (a guitar note always has them) and stays or grows at its frequency gets a narrow
notch (6 dB, deepened in 3 dB steps up to 18 dB). After 5 quiet seconds the notch flattens out again; if the
howl comes back, it starts at its old depth and is held longer. If a howl goes on at full depth, the output is
pulled down for a moment. With headphones the guard is off. A notch system wins only a few dB before feedback;
the distance between phone and guitar still matters most.

## License

MIT OR Apache-2.0. See `NOTICE.md` for reused code and dependencies.
