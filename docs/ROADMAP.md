# Roadmap

Guitar Pal today is an effect, a listener and a looper. The effect has reverb and echo. The
listener detects notes, chords and the beat (`fx::listen`, published on `music.events`). The looper has named
loops on a bar grid. The goal is a companion on the phone:
- a guess at the next chord;
- slips noticed and fixed in the next pass;
- optional bass accompaniment;
- remote control of a DAW.

These rules hold throughout:
- The code stays MIT OR Apache-2.0.
- Pure logic goes in `rust/fx` and can be tested without devices, threads or mq-bridge.
- Adapters (topics, threads) go in `rust/guitar_pal`.
- Every new kind of event is JSON on an mq-bridge topic, like `music.events`.

## Current priority

What is there has to work: every control has a test on the running app (`./build.sh test-app`) before anything new
comes in. Next, map MIDI input from foot controllers such as the HX Stomp to existing actions.

Removed on 2026-12-23, by decision and not to be brought back without a new one:
- voice commands (Parakeet, Silero VAD);
- the shared looper (phone records, Mac plays, over ZeroMQ);
- the feedback guard: the microphone no longer plays over a loudspeaker, so there was nothing left to guard.

## Open to-dos

Collected on 2026-12-23. Nothing here is scheduled or decided yet.

Simpler code:
- Two ways to record: the normal one, and "count-in, then whole bars" with its own logic. Remove the second one if
  nobody uses it (to be decided first).
- Split `godot/main.gd`, which runs the whole main screen in almost 900 lines.
- Three counters track "changed since" (`Desk::generation`, `slot_edits`, `slot_revision`): check whether one is enough.
- Rename, Retake and Delete exist twice, as buttons and in the menu on a long press.

Odd or missing in the app:
- The metronome only clicks while the looper runs.
- Tapping the part that is playing does nothing.
- The Delete and Retake buttons only show while a part plays.
- "Restore defaults" does not ask first.
- Saving a song stalls the screen for a moment.
- The scrollbar covers a little of the right edge while the effects are open.

Limits of layers:
- They have no volume of their own.
- A part with layers cannot be trimmed.
- After a song is saved and opened again, its layers are a fixed part of the loop.

To check on real hardware:
- Layers with a real guitar and headphones, and the measured delay over Bluetooth.
- A real foot pedal.
- The microphone switch on the phone: headphones on and off, then unplugged while a loop plays.

## Phases

| Phase | Content | Value | Effort |
|---|---|---|---|
| 1 ✓ | Bar grid (`fx::clock`), looper with named loops (`fx::looper`), called up by button, timeline in the UI | high | medium |
| 4 | DAW and accompaniment (below) | medium | medium |
| 5 | Harmony model (Chordonomicon) and song form (below) | medium-high | medium-high |
| 6 | Slips (below) | medium | medium |

### Phase 4: DAW and accompaniment

Control of Ableton Live was removed: it relied on AbletonOSC, which accepts commands from the whole network
without a password. It may return once the desktop app can install its own script in Live that opens no network
port, for example over the `ipc://` transport of mq-bridge. Whether mq-bridge runs inside Live is not tested yet.

Accompaniment is rule-based:
- drums come from the grid;
- the bass follows the chord of each bar: root on the 1, the fifth, approach notes, and walking for blues;
- a small synth plays both.

Guitar accompaniment derived from the bass is not worth it.

### Phase 5: harmony model (Chordonomicon) and form

The training pipeline lives in `training/` and uses Python with uv.

Data preparation:
- a parser and a key estimate;
- key-relative tokens on the vocabulary of `fx::chord::Quality`.

Models:
- baselines: Markov chains of order 1-3, and music-theory rules;
- XGBoost `multi:softprob`, exported to ONNX with onnxmltools;
- then a small GRU (1-4 M parameters), also exported to ONNX.

Evaluation:
- the data is split by artist;
- the metrics are top-1 and top-3 accuracy;
- a second head predicts the next section.

In the app the model adds:
- an HMM for chord detection;
- a "next chord" display;
- look-ahead for the accompaniment;
- sections recognized without a command (self-similarity plus the model).

Optional: Basic Pitch, with evaluation on GuitarSet. The model itself is an optional download under CC BY-NC
(see the license section).

### Phase 6: slips

For each bar, the chord and the onset density are compared with the majority of the passes, and a bar that
differs is marked. Auto-correction replaces the bar with the best other take, using a crossfade. This needs
headphones or line-in. Correction at the level of single notes is not worth it.

## Why Phase 1 was the looper and not the ONNX model

- The Chordonomicon model predicts the *next* chord; it does not *recognize* audio. It makes detection more
  reliable only later, as a prior while decoding (Phase 5).
- Chordonomicon has section tags (`<verse_1>`, `<chorus_1>`, `<bridge_1>`, `<solo_1>`), but no bars, durations
  or timestamps. Bar and spacing can only come from live playing, so the bar grid comes first.
- The bar grid, sections and takes are the data model everything else builds on: form detection, prediction
  timing, slips per bar, "Chorus from the next bar on", and the DAW.
- The looper is useful at once and carries no ML risk. The training pipeline is independent and can be worked on
  at any time.

## What ONNX is for

ONNX is only the format in which finished models run on the phone, through mq-bridge-onnx (ort). `ort` ships
prebuilt binaries for `aarch64-linux-android` (checked in ort-sys rc.15). Neither is in the app today. Two models are
planned:

| Model | mq-bridge-onnx task | Phase | Purpose |
|---|---|---|---|
| Harmony model, trained here on Chordonomicon | `score` (XGBoost) or `tensor` (GRU) | 5 | See below |
| Basic Pitch (Spotify, Apache-2.0), optional | `tensor` | 5 | Single notes in chords, where YIN and the chroma templates fall short |

What the harmony model takes and gives:
- **Input:** the last 8 chords relative to the key (degree 0-11 and quality), the fifths between them, the
  current section (Verse, Chorus, …), the position in it, and the genre (optional).
- **Output:** probabilities for the next chord (about 96 classes), and a second head with probabilities for the
  next section. The second head learns from the section tags, for example "after Verse ×2 usually Chorus".

What the app does with it:
1. **Steadier chord detection:** the probabilities become the transitions of an HMM, decoded with Viterbi over
   the chroma. Unclear cases (Am or C?) are settled by what is harmonically plausible. This is the main gain.
2. **The accompaniment can look ahead (Phase 4):** bass and drums know the likely next chord, and the approach
   notes, before the change.
3. **"Next chord likely: F / G":** helps when jamming and improvising.
4. **Sections without a command:** when nobody says what part it is, the model suggests whether Verse, Chorus or
   Bridge is playing.
5. **Slip or intent (Phase 6):** a chord that fits neither the song so far nor the harmony is probably a slip.

Without the Chordonomicon model the app falls back on music-theory rules (cadences, the circle of fifths) and on
what was played in the session so far. Once a song has been played through, that session prediction is the
strongest anyway. The Chordonomicon model mainly helps on the first pass, when improvising, and in detection.
The looper does not need it, which is why it comes after looper and accompaniment.

## Similar projects

| Project | What | Usable here? |
|---|---|---|
| Reflexive Looper (Pachet/Marchini, NIME 2017) | Live looper that recognizes sections from guitar audio | Research, no code: the idea only |
| Moises "Sections", Chordify | Sections and chords in recordings | Proprietary, offline |
| PyMusicLooper, pychorus | Loop points or the chorus in files | Offline; the method (self-similarity) only |
| SooperLooper, Luppp, Giada | Open-source loopers | GPL: concepts only, no code |
| Spotify Basic Pitch | Polyphonic note transcription, ONNX | Apache-2.0: a candidate for better note detection |
| BeatNet / BeatNet+ | Online beat, downbeat and meter (CRNN plus particle filter) | CC BY 4.0, PyTorch: the method, perhaps the weights with attribution |
| madmom | Beat and downbeat | Code BSD, models CC BY-NC-SA: not to be taken over |
| ChordBert (HF), the Chordonomicon paper | Chord prediction on Chordonomicon | Shows there is enough data even for small transformers |
| GuitarSet | Guitar audio with annotations | CC BY 4.0: evaluation set for detection |
| music-bassline-generator | Rule-based bass lines from chord symbols | Confirms that rules are enough for the bass |

No finished open-source project combining live guitar, automatic sections and a looper on the phone was found.

## License (not legal advice)

- **Chordonomicon:** the code on GitHub is Apache-2.0; the data on Hugging Face is `cc-by-nc-4.0`. The chord
  sequences come from user tabs. The paper considers them not copyrightable, but the creators' database right
  (EU, sui generis) remains.
- **The light-grey route in Germany and the EU:**
  - Text and data mining under § 44b UrhG (Art. 4 DSM Directive) allows copies for mining, also commercially,
    unless a machine-readable reservation exists. It covers databases too (§ 87c).
  - CC 4.0, Section 2(a)(2): where a statutory exception applies, the license does not.
  - So training, and a model that does not reproduce songs, would be defensible. The copies must be deleted
    after training (§ 44b (2)).
- **Open questions:**
  - Whether § 44b covers AI training is disputed in the literature.
  - LG Hamburg (LAION, 2024) decided under § 60d, not § 44b.
  - In the US everything hinges on fair use.
  - CC itself says that where the license applies, NC applies to sharing the model too.
- **Decision:**
  - The repo holds code only (MIT/Apache). No data, derived tables or SQLite dumps go into it.
  - The trained model is an optional download under CC BY-NC 4.0, with a model card on its origin.
  - By default the app runs without it, on the session model and the theory prior.
  - The § 44b route is documented and may allow relicensing later.
- **Input features are key-relative only:** degree, quality, fifths, section, position and genre. There are no
  song, artist or Spotify IDs, so no song recognition either.
- **Your own songs:** they are saved as human-readable JSON (`songs/<name>.json`). SQLite is not needed.
