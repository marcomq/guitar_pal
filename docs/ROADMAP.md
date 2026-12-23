# Roadmap

Guitar Pal today is an effect, a listener and a looper. The effect has reverb, echo and a feedback guard. The
listener detects notes, chords and the beat (`fx::listen`, published on `music.events`). The looper has named
loops on a bar grid. The goal is a companion on the phone:
- loops that record and switch by voice;
- a guess at the next chord;
- slips noticed and fixed in the next pass;
- optional bass accompaniment;
- remote control of a DAW.

These rules hold throughout:
- The code stays MIT OR Apache-2.0.
- Pure logic goes in `rust/fx` and can be tested without devices, threads or mq-bridge.
- Adapters (topics, threads, ONNX) go in `rust/guitar_pal`.
- Every new kind of event is JSON on an mq-bridge topic, like `music.events`.

## Current priority

Validate the shared looper on real Android and macOS devices.
Next, map MIDI input from foot controllers such as the HX Stomp to existing actions.
Keep touch controls independent of speech recognition. Live audio streaming follows
separately.

## Phases

| Phase | Content | Value | Effort |
|---|---|---|---|
| 1 ✓ | Bar grid (`fx::clock`), looper with named loops (`fx::looper`), called up by button or by name, timeline in the UI | high | medium |
| 2 ✓ | Voice commands (below) | high | medium |
| 3 | Hands-free recording and playback by voice (below) | high | medium-high |
| 4 | DAW and accompaniment (below) | medium | medium |
| 5 | Harmony model (Chordonomicon) and song form (below) | medium-high | medium-high |
| 6 | Slips (below) | medium | medium |

### Phase 2: voice commands

The pieces:
- Parakeet runs through the mq-bridge-onnx task `transcribe`, with VAD, as in llm_pal.
- `voice::Grammar` turns the text into commands. It handles German and English, is pure logic, and is tested
  with text.
- The commands are the same `Command::Loop` and `Command::LoopTempo` messages on `fx.control`.

The words it understands:
- slot names ("Chorus", "Strophe");
- start, stop, solo, metronome;
- "Blues, B major, 3/4, 130 BPM" (grammar only).

The feature `asr` of mq-bridge-onnx pulls in `tokenizers` and `onig`, which is C. The C bans in
`rust/deny.toml` are dropped then. The license check stays: no GPL.

The risk is ASR next to a loud guitar. Headphones, VAD and a wake word ("Pal, …") help.

Done: `guitar_pal::speech` (thread), `vad` (Silero + segmenter), `downloader` (in-app download, sha256),
`voice` (grammar). The wake word is a switch, off by default. Tested end to end with commands spoken by
macOS `say`: "Strophe aufnehmen" and "Chorus spielen" reach the looper after 0.5 s of silence plus the
transcription (M1). Parakeet writes German-sounding English its own way ("Korus", "Pell" for "Pal"); such spellings go into
`looper::SYNONYMS` and `voice::WAKE` as they turn up. Still open: tests with a real voice next to a guitar,
on the phone.

### Phase 3: hands-free recording and playback by voice

"Verse" records the verse. "Chorus" ends the verse and records the chorus. Later, "Verse" plays the verse loop.
The rule is the one the button already follows: an empty slot records, a full one plays, and "Verse again"
records it anew.

- **The command comes late.** Speech recognition takes 0.5-1 s. The looper therefore always records into a ring
  of the last 30 s, which is already in place since Phase 1. A section starts on the bar line nearest to the
  command, even if that line has passed. "Chorus" also ends the verse on its nearest bar line.
- **Tempo without a count:** it comes from `rhythm::Tempo` and from the spacing of chord changes. A spoken tempo
  ("130 BPM") or a tapped one takes precedence.
- **Downbeat:** chord changes mostly fall on the 1. Accents (flux) add evidence, and a prior on the meter
  assumes 4/4 unless 3/4 was said. This goes into a new pure module `fx::meter`, tested on synthetic chord
  sequences.
- **Cutting:** a section's length is rounded to whole bars, preferring 2, 4, 8 or 16. A measured length close to
  one of those is rounded to it; otherwise the real number of whole bars stays. The seams crossfade.
- **Fallback:** without a sure downbeat, the first strum after the command counts as the 1. An optional count-in
  with the metronome is offered.
- **Display:** as in Phase 1, but with measured bars instead of set ones, and a countdown in the last bar.
- **Testing:** recordings of your own songs, as WAV files with spoken commands, run through the whole chain as an
  integration test. The test measures the error of each cut in ms against hand-placed marks.

Done (3a, while the grid is set): a voice command carries `late_ms`, the time since the speech began
(`vad::Utterance::since_onset`). `fx::looper::Looper::command_late` then starts and ends takes, and switches
slots, on the bar line nearest to that moment, even a past one: a past take end plays the loop on from where it
would be now, and a past switch enters the new loop mid-way. A full slot said while another records ends that
take. In the end-to-end test a command reaches the looper 1.5-1.8 s after the speech began (M1). Still open (3b):
tempo, downbeat and cutting without a set grid (`fx::meter`), the fallback, the countdown and the WAV song tests.

### Phase 4: DAW and accompaniment

With the optional feature `share`, Guitar Pal on macOS hosts a paired phone through mq-bridge ZeroMQ with CURVE.
It was meant as the way to the DAW and is off by default since the control of Live was removed.
The phone records clean parts and sends completed loops for playback on the Mac.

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
prebuilt binaries for `aarch64-linux-android` (checked in ort-sys rc.15). Three models are planned:

| Model | mq-bridge-onnx task | Phase | Purpose |
|---|---|---|---|
| Parakeet TDT (NVIDIA, CC-BY-4.0) | `transcribe` | 2 | Speech to text for the commands |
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
The looper does not need it, which is why it comes after looper, voice and accompaniment.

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
- **Parakeet TDT** is CC-BY-4.0: a download with attribution, as in llm_pal.
