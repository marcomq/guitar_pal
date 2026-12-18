# Notices

Guitar Pal, Copyright (c) 2026 Marco Mengelkoch, is licensed under MIT OR Apache-2.0 (see `LICENSE-MIT`,
`LICENSE-APACHE`).

## Origin of reused code

| Part | From | Note |
|---|---|---|
| `rust/guitar_pal/src/audio/` (duplex setup, mic ring, device choice) | glo-mobile `rust/glo-core/src/audio.rs` | Written by the same author, who licenses it here under MIT OR Apache-2.0. glo-mobile as a whole is GPL-3.0 because of its firmware; no firmware or port code is used here. |
| `rust/fx/src/display.rs` (spectrum bands, triggered waveform), `godot/flower.gdshader` (flower and loudspeaker) | glo-mobile (flono) `rust/glo-core/src/spectrum.rs`, `godot/glo.gdshader` | Same author, licensed here under MIT OR Apache-2.0. The shader's water caustic (after a Shadertoy original) is replaced by own noise. |
| `rust/guitar_pal/src/platform/` (JavaVM/Context lookup, logcat) | llm_pal (MIT OR Apache-2.0) | Same author. |
| `build.sh`, `godot/export_presets.cfg`, `.github/workflows/release.yml` | llm_pal, trippy-synth | Same author. |

The DSP in `rust/fx` (reverb, echo, notch filters, feedback detection) is written for this project. The
feedback detection follows the criteria described by T. van Waterschoot and M. Moonen, "Comparative evaluation
of howling detection criteria in notch-filter-based howling suppression", AES 2010; no code is taken from it.

## Dependencies

| Component | License |
|---|---|
| Godot Engine and its third-party components (APK runtime) | MIT and others (`Engine.get_copyright_info()`) |
| godot-rust (gdext) | MPL-2.0 |
| cpal | Apache-2.0 |
| mq-bridge, tokio, serde, rtrb, realfft/rustfft, thiserror and other crates | MIT and/or Apache-2.0 |

`cargo deny check licenses bans sources` (config in `rust/deny.toml`) checks that no GPL dependency and no
C/C++ build comes in.
