extends "res://tests/app_driver.gd"
## Uses the whole app as a player does and measures what it does to the sound: `./build.sh test-app`. Every
## control has to be pressed at least once. `./build.sh` wants the line "App tests: ok"; a script error ends a
## check early without failing the program.

const Settings = preload("res://settings.gd")
const G := [98.0, 146.8, 196.0, 246.9]
const D := [146.8, 220.0, 293.7, 370.0]
const EM := [82.4, 123.5, 164.8, 246.9]
const C := [130.8, 164.8, 261.6, 329.6]
const AM := [110.0, 164.8, 220.0, 329.6]
const F := [87.3, 130.8, 174.6, 261.6]
const BPM := 120.0
## Seconds of a bar in 4/4 at `BPM`.
const BAR := 2.0
## Levels of what counts as sound, and as silence.
const LOUD := 0.002
const QUIET := 0.0002
var _verse := strummed([G, D, EM, C], BPM)
var _chorus := strummed([AM, F, C, G], BPM)
var _took := 0


func _initialize() -> void:
	Engine.max_fps = 0
	OS.low_processor_usage_mode = false
	if not own_folder(OS.get_environment("RUN")):
		print("App tests: stopped, this is not the test's own folder: ", OS.get_user_data_dir())
		quit(1)
		return
	_run()


func _run() -> void:
	await process_frame
	await _start()
	var only := OS.get_environment("ONLY")
	for part in [_live_guitar, _faders, _first_part, _trim, _delete_undo_retake, _layers, _names, _next_part, _part_menu,
			_order, _songs, _import, _playing_settings, _pedal, _restart, _take_settings, _latency, _mics, _defaults]:
		if only == "" or part.get_method() in only.split(","):
			var since := Time.get_ticks_msec()
			await part.call()
			print("%5.1f s  %s" % [(Time.get_ticks_msec() - since) / 1000.0, part.get_method().trim_prefix("_")])
	if only == "":
		for id in never_pressed():
			check(false, "never pressed: " + id)
	print("%d controls" % how_many())
	print("App tests: ok" if _failures == 0 else "App tests: %d failed" % _failures)
	app.free()
	app = null
	quit(mini(_failures, 1))


# --- What the player does again and again -----------------------------------------------------------------

func _start() -> void:
	await open_app()
	guitar.take_event.connect(func(kind: String, _s, _b, _t, _p, _c, _w, _st, _a) -> void:
		if kind == "took":
			_took += 1)
	check(guitar.is_running() and app._info.text == "Microphone ready", "the app starts: " + app._info.text)
	await frames(3)
	look()


func _is(key: String, value: Variant) -> Callable:
	return func() -> bool: return app._loop.get(key) == value


func _shown(dialog: Window, yes := true) -> Callable:
	return func() -> bool: return dialog.visible == yes


func _settings_open() -> void:
	if not app._settings_menu.visible:
		await press(button(app, "⚙"), "⚙", _shown(app._settings_menu))


func _settings_close() -> void:
	if app._settings_menu.visible:
		await press(app._settings_menu.get_ok_button(), "Settings: Done", _shown(app._settings_menu, false))


func _switch(key: String, on: bool) -> void:
	await _settings_open()
	if app._settings[key] != on:
		var c: CheckButton = app._settings_menu._controls[key]
		await press(c, "switch " + key, func() -> bool: return app._settings[key] == on and c.button_pressed == on)


func _number(key: String, value: int) -> void:
	await _settings_open()
	await type(app._settings_menu._controls[key].get_line_edit(), key, str(value))
	check(app._settings[key] == value, "%s: typed %d, is %s" % [key, value, app._settings[key]])


## ●, `input`, ■ Done; the slot of the new part, -1 when there is none.
func _record(input: PackedFloat32Array) -> int:
	await press(app._rec, "● Record", func() -> bool: return app._take == "listening")
	return await _until_done(input)


## ↻, `input`, ■ Done.
func _retake(input: PackedFloat32Array) -> void:
	await press(app._retake_button, "↻ Retake", func() -> bool: return app._take == "listening")
	await _until_done(input)


func _until_done(input: PackedFloat32Array) -> int:
	check(app._rec.text == "■ Done", "● becomes ■ Done")
	await play(input)
	var before := _took
	await press(app._rec, "■ Done", func() -> bool: return _took > before and app._take == "", 0.0, 15.0)
	return app._loop.playing


func _no_parts() -> bool:
	return app._song.order.is_empty()


func _delete_all() -> void:
	await _settings_open()
	await press(button(app._settings_menu, "Delete all parts"), "Delete all parts", _shown(app._confirm))
	await press(app._confirm.get_cancel_button(), "Delete all: No", _shown(app._confirm, false))
	check(not _no_parts(), "No deletes nothing")
	await _settings_open()
	await press(button(app._settings_menu, "Delete all parts"), "Delete all parts", _shown(app._confirm))
	await press(app._confirm.get_ok_button(), "Delete all: yes",
		func() -> bool: return _no_parts() and app._bars(0) == 0 and app._loop.playing == -1)


func _stop() -> void:
	if app._sounds():
		await press(app._song_button, "■ Stop", _is("playing", -1))


func _effects_open() -> void:
	if not app._effects.visible:
		await press(button(app, "EFFECTS  ▸"), "EFFECTS", func() -> bool: return app._effects.visible)


func _effects_close() -> void:
	await press(button(app, "EFFECTS  ▾"), "EFFECTS", func() -> bool: return not app._effects.visible)


func _fader(knob: String, value: float) -> void:
	await slide(app._effects._faders[knob], knob, value)


# --- The guitar itself ------------------------------------------------------------------------------------

## The switch decides, except that nobody hears the guitar over a loudspeaker: it would howl.
func _live_guitar() -> void:
	for on in [false, true, false]:
		await _switch("monitor", on)
		for headphones in [true, false, null]:
			var state := JSON.stringify({"kind": "headphones", "connected": headphones})
			check(guitar.publish("fx.control", state), "headphones: " + state)
			await fade_away()
			var sound := level(await hear(2.0, _verse.slice(0, 2 * RATE)))
			var want: bool = on and headphones != false
			check(sound > LOUD if want else sound < QUIET,
				"switch %s, headphones %s: level %.5f" % [on, headphones, sound])
	await _settings_close()


## One click into the microphone, and what comes back.
func _echoes() -> PackedFloat32Array:
	await fade_away()
	var noise := RandomNumberGenerator.new()
	noise.seed = 5
	var click := PackedFloat32Array()
	for i in 240:
		click.append(noise.randf_range(-0.5, 0.5) * (1.0 - i / 240.0))
	return await hear(4.0, click)


func _faders() -> void:
	await _switch("monitor", true)
	await _settings_close()
	await _effects_open()
	await _fader("reverb_mix", 0.0)
	await _fader("echo_mix", 0.0)
	var dry := await _echoes()
	check(level(dry, 0.05) < QUIET, "without hall and echo nothing follows: %.5f" % level(dry, 0.05))

	await _fader("output_gain_db", -20.0)
	var soft := await _echoes()
	await _fader("output_gain_db", 0.0)
	var strong := await _echoes()
	var gain := linear_to_db(level(strong, 0.0, 0.05) / level(soft, 0.0, 0.05))
	check(absf(gain - 20.0) < 2.0, "Volume from -20 to 0 dB: %.1f dB louder" % gain)

	await _fader("output_gain_db", 20.0)
	var boosted := await _echoes()
	check(level(boosted, 0.0, 0.05) > 1.5 * level(strong, 0.0, 0.05), "Volume above 0 dB: louder still")
	await _fader("output_gain_db", 0.0)
	for knob in ["low_db", "high_db"]:
		await _fader(knob, -12.0)
		var less := _brightness(await _echoes())
		await _fader(knob, 12.0)
		var more := _brightness(await _echoes())
		check(more > 1.1 * less if knob == "high_db" else less > 1.02 * more,
			"%s tilts the sound: %.3f, %.3f" % [knob, less, more])
		await _fader(knob, 0.0)

	await _fader("reverb_mix", 0.6)
	var hall := await _echoes()
	check(level(hall, 0.1, 1.0) > 20.0 * level(dry, 0.1, 1.0) + 1e-5, "Hall Mix: a tail")
	var effects_on: CheckButton = app._effects.on_switch
	await press(effects_on, "Effects off", func() -> bool: return not effects_on.button_pressed)
	var off := await _echoes()
	check(level(off, 0.05) < QUIET, "effects off: no hall, %.5f" % level(off, 0.05))
	check(level(off, 0.0, 0.05) > LOUD, "effects off: the guitar itself stays")
	await press(effects_on, "Effects on", func() -> bool: return effects_on.button_pressed)
	for knob in ["room", "wood", "tone"]:
		await _fader(knob, 0.0)
		var low := await _echoes()
		await _fader(knob, 1.0)
		var high := await _echoes()
		var alike := likeness(low.slice(2400, RATE), high.slice(2400, RATE))
		check(alike < 0.9, "%s changes the hall: likeness %.2f" % [knob, alike])
		if knob == "tone":
			var dull := _brightness(low.slice(RATE / 4, RATE))
			var bright := _brightness(high.slice(RATE / 4, RATE))
			check(bright > 2.0 * dull, "Tone up is brighter: %.3f, %.3f" % [dull, bright])
	await _fader("decay_s", 0.5)
	var short := await _echoes()
	await _fader("decay_s", 6.0)
	var long := await _echoes()
	check(level(long, 1.5, 3.0) > 5.0 * level(short, 1.5, 3.0) + 1e-6, "Length: a longer tail")

	await _fader("reverb_mix", 0.0)
	await _fader("echo_mix", 0.8)
	# The echoes go from side to side: the left one hears the first, the third, ...
	await _fader("echo_feedback", 0.0)
	for ms in [250.0, 900.0]:
		await _fader("echo_ms", ms)
		var one := await _echoes()
		var at := (loudest(one, 0.1) - loudest(one, 0.0, 0.05)) / float(RATE) * 1000.0
		check(absf(at - app._effects._faders.echo_ms.value) < 15.0, "Echo Time %d: it comes after %d ms" % [ms, at])
		check(level(one, ms / 1000.0 + 0.1) < QUIET, "Repeat 0: only one echo")
	await _fader("echo_ms", 250.0)
	await _fader("echo_feedback", 0.7)
	var many := await _echoes()
	check(level(many, 0.7, 0.8) > LOUD, "Repeat: a third echo, %.5f" % level(many, 0.7, 0.8))
	await _fader("echo_mix", 0.0)
	await _effects_close()
	await _switch("monitor", false)
	await _settings_close()
	await fade_away()


## How much of it is high.
func _brightness(sound: PackedFloat32Array) -> float:
	var steps := PackedFloat32Array()
	for i in range(1, sound.size()):
		steps.append(sound[i] - sound[i - 1])
	return level(steps) / (level(sound) + 1e-9)


# --- Parts ------------------------------------------------------------------------------------------------

func _first_part() -> void:
	check(app._song_button.disabled, "▶ Song is off without a part")
	var slot := await _record(times(_verse, 3.1))
	check(slot == 0 and app._bars(0) == 4, "4 bars played 3 times are a loop of 4: %d" % app._bars(0))
	check(app._parts._part_buttons[0].visible, "the part has a button")
	await fade_away()
	var both := await hear(8 * BAR)
	var one := both.slice(0, both.size() / 2)
	var two := both.slice(both.size() / 2)
	check(level(one) > LOUD, "the loop plays: %.5f" % level(one))
	check(likeness(one, two) > 0.95, "it plays in a circle: %.2f" % likeness(one, two))
	await _stop()
	await fade_away()
	var after := level(await hear(1.0))
	check(after < QUIET, "■ Stop is silent: %.5f" % after)
	await press(app._song_button, "▶ Song", _is("playing", 0))
	await fade_away()
	check(level(await hear(2.0)) > LOUD, "▶ Song sounds")


## Ended between two bar lines, a take can be the shorter or the longer length.
func _trim() -> void:
	await _retake(times(_verse, 0.875))
	var suggested_bars: int = app._bars(0)
	var other: Button
	for b in app._choices.get_children():
		if b.text.ends_with(" bars") and int(b.text) != suggested_bars:
			other = b
	if check(other != null, "another length is offered than %d" % suggested_bars):
		var bars := int(other.text)
		await press(other, "other length", func() -> bool: return app._bars(0) == bars and app._take == "")
	for how in ["cancel", "apply", "suggested"]:
		await press(button(app._choices, "Trim…"), "Trim…", func() -> bool: return _trim_dialog() != null)
		var dialog := _trim_dialog()
		if dialog == null:
			return
		var before: int = app._bars(0)
		var suggested := dialog.find_children("*", "Button", true, false).filter(
			func(b: Button) -> bool: return b.text.begins_with("Use suggested"))
		var spins := dialog.find_children("*", "SpinBox", true, false)
		match how:
			"cancel":
				await press(dialog.get_cancel_button(), "Trim: Cancel", func() -> bool: return _trim_dialog() == null)
				check(app._bars(0) == before, "Cancel trims nothing")
			"apply":
				await type(spins[0].get_line_edit(), "First bar", "2")
				await type(spins[1].get_line_edit(), "Last bar", "3")
				await press(dialog.get_ok_button(), "Trim: Apply", func() -> bool: return app._bars(0) == 2)
			"suggested":
				await press(suggested[0], "Trim: suggested", func() -> bool: return app._bars(0) == suggested_bars)
				await until(func() -> bool: return _trim_dialog() == null)
	await _retake(times(_verse, 3.1))


func _trim_dialog() -> ConfirmationDialog:
	for child in app.get_children():
		if child.get_script() == preload("res://trim_dialog.gd") and not child.is_queued_for_deletion():
			return child
	return null


func _delete_undo_retake() -> void:
	await press(app._delete_button, "✕ Delete", func() -> bool: return _no_parts() and app._bars(0) == 0)
	await fade_away()
	check(level(await hear(1.0)) < QUIET, "a deleted part is silent")
	await press(app._undo_button, "↶ Undo", func() -> bool: return app._song.order == [0] and app._bars(0) == 4)
	await _stop()
	await press(app._song_button, "▶ Song", _is("playing", 0))
	await fade_away()
	check(_chorusness(await hear(4 * BAR)) < 1.0, "Undo brings the sound back")
	await _retake(times(_chorus, 3.1))
	check(app._song.order == [0], "a retake is the same part: %s" % [app._song.order])
	await fade_away()
	check(_chorusness(await hear(4 * BAR)) > 1.5, "the retake sounds new")
	await press(app._undo_button, "↶ Undo", func() -> bool: return app._msg.text.contains("is back"))
	await _stop()
	await press(app._song_button, "▶ Song", _is("playing", 0))
	await fade_away()
	check(_chorusness(await hear(4 * BAR)) < 1.0, "Undo brings back what was there before the retake")


## Above 1 it is the chorus, below 1 the verse: only the chorus has a low F, only the verse an E minor.
func _chorusness(sound: PackedFloat32Array) -> float:
	return strength(sound, 87.3) / strength(sound, 123.5)


func _has_layers(n: int) -> Callable:
	return func() -> bool: return app._layers(0) == n and not app._is_layering()


func _whistle() -> float:
	await fade_away()
	return strength(await hear(4 * BAR), 1760.0)


## A whistle over the verse is a layer: it comes with the loop, and off and on again by itself.
func _layers() -> void:
	var before := await _whistle()
	var tone := PackedFloat32Array()
	for i in int(4 * BAR * RATE):
		tone.append(0.1 * sin(TAU * 1760.0 * i / RATE))
	var layering := func() -> bool: return app._is_layering()
	await press(app._layer_button, "+ Layer", layering)
	check(app._rec.disabled and not app._undo_button.visible, "first the layer is ended")
	await play(tone)
	await press(app._layer_button, "■ Done", _has_layers(1))
	var with := await _whistle()
	check(with > 20.0 * before, "the layer is heard: %.6f, before %.6f" % [with, before])
	check(_chorusness(await hear(4 * BAR)) < 1.0, "with the loop below")
	await press(app._undo_button, "↶ Undo", _has_layers(0))
	var off := await _whistle()
	check(off < 0.1 * with, "Undo takes it off: %.6f" % off)
	await press(app._redo_button, "↷", _has_layers(1))
	var again := await _whistle()
	check(absf(again / with - 1.0) < 0.1, "Redo puts it back: %.6f, %.6f" % [again, with])
	await press(app._undo_button, "↶ Undo", _has_layers(0))
	await _plug(false)
	await press(app._layer_button, "+ Layer over the speaker", func() -> bool: return app._msg.text.contains("headphones"))
	check(not app._is_layering(), "no layer over the speaker")
	await _plug(true)
	await until(func() -> bool: return guitar.headphones())
	await press(app._layer_button, "+ Layer, not measured", _shown(app._latency_dialog))
	await _close_latency()
	await press(app._layer_button, "+ Layer, not measured again", layering)
	await _stop()
	check(await until(_has_layers(1)), "Stop ends the layer")
	await _plug(null)
	await press(app._song_button, "▶ Song", _is("playing", 0))
	await press(app._undo_button, "↶ Undo", _has_layers(0))


func _open_part(slot: int) -> void:
	await press(app._parts._part_buttons[slot], "hold a part", _shown(app._part_menu), 0.7)


func _named(slot: int, name: String) -> Callable:
	return func() -> bool: return app._name(slot) == name and not app._part_menu.visible


func _names() -> void:
	await press(app._rename_button, "Rename", _shown(app._part_menu))
	await press(button(app._part_menu, "Bridge"), "Bridge", _named(0, "Bridge"))
	for name in ["Verse", "Chorus", "Solo", "Intro"]:
		await _open_part(0)
		await press(button(app._part_menu, name), name, _named(0, name))
	await _open_part(0)
	await type(app._part_menu._edit, "own name", "Riff", false)
	await press(button(app._part_menu, "OK"), "own name: OK", _named(0, "Riff"))
	await _open_part(0)
	await type(app._part_menu._edit, "own name", "Lick")
	check(_named(0, "Lick").call(), "own name and Enter: " + app._name(0))
	await _open_part(0)
	await press(app._part_menu.get_ok_button(), "Part: Close", _shown(app._part_menu, false))
	check(app._song_label.text == "Song: Lick", "the song shows the name: " + app._song_label.text)


## A second part, and the change from one to the other.
func _next_part() -> void:
	var slot := await _record(times(_chorus, 3.1))
	check(slot == 1 and app._bars(1) == 4 and app._song.order == [0, 1], "a second part: %s" % [app._song.order])
	await press(app._parts._part_buttons[0], "tap a part", _is("queued", 0))
	check(await until(_is("playing", 0), 10.0), "the tapped part comes")


func _part_menu() -> void:
	await fade_away()
	var before := level(await hear(4 * BAR))
	await _open_part(0)
	await slide(app._part_menu._volume, "part volume", 0.0)
	await press(app._part_menu.get_ok_button(), "Part: Close", _shown(app._part_menu, false))
	await fade_away()
	var silent := level(await hear(BAR))
	check(silent < QUIET, "volume 0 is silent: %.5f" % silent)
	await _open_part(0)
	await slide(app._part_menu._volume, "part volume", 2.0)
	await press(app._part_menu.get_ok_button(), "Part: Close", _shown(app._part_menu, false))
	await fade_away()
	var loud := level(await hear(4 * BAR)) / before
	check(loud > 1.7 and loud < 2.3, "volume 200 %% is twice as much: %.2f" % loud)
	await _open_part(0)
	await slide(app._part_menu._volume, "part volume", 1.0)
	await press(button(app._part_menu, "↻ Record again"), "↻ Record again",
		func() -> bool: return app._take == "listening")
	await _until_done(times(_verse, 3.1))
	check(app._song.order == [0, 1] and app._name(0) == "Lick", "recorded again under its name")
	await _open_part(1)
	await press(button(app._part_menu, "✕ Delete"), "Part: ✕ Delete", func() -> bool: return app._song.order == [0])
	await press(app._undo_button, "↶ Undo", func() -> bool: return app._song.order == [0, 1])
	var path := OS.get_user_data_dir().path_join("part.wav")
	app._exporter.path = path
	await _open_part(1)
	await press(button(app._part_menu, "Export as WAV …"), "Part: Export",
		func() -> bool: return app._msg.text == "Exported: part.wav", 0.0, 20.0)
	_check_wav(path, 4 * BAR)


func _check_wav(path: String, seconds: float) -> void:
	var wav := FileAccess.get_file_as_bytes(path)
	var data := 0
	for i in range(12, mini(wav.size(), 200)):
		if wav.slice(i, i + 4) == "data".to_ascii_buffer():
			data = i + 8
	if not check(wav.slice(8, 12) == "WAVE".to_ascii_buffer() and data > 36, path.get_file() + " is a WAV file"):
		return
	var length := (wav.size() - data) / float(wav.decode_u32(28))
	# A song goes on until its hall has died away.
	check(length > seconds - 0.1 and length < seconds + 4.0, "%s: %.1f s, not %.1f" % [path.get_file(), length, seconds])
	check(wav.slice(data).count(0) < (wav.size() - data) / 2, path.get_file() + " has sound")


# --- The song ---------------------------------------------------------------------------------------------

func _order() -> void:
	await _stop()
	var song: RefCounted = app._song
	var menu: AcceptDialog = app._song_menu
	await press(button(app, "Order ✎"), "Order ✎", _shown(menu))
	await press(menu._entries.get_child(0), "×2", func() -> bool: return song.entries() == [[0, 2], [1, 1]])
	await press(menu._add.get_child(0), "add", func() -> bool: return song.entries() == [[0, 2], [1, 1], [0, 1]])
	await press(menu._entries.get_child(1), "hold removes",
		func() -> bool: return song.entries() == [[0, 2], [0, 1]], 0.7)
	await press(button(menu, "As recorded"), "As recorded", func() -> bool: return song.entries() == [[0, 1], [1, 1]])
	await press(menu._entries.get_child(0), "×2", func() -> bool: return song.entries() == [[0, 2], [1, 1]])
	await press(menu.get_ok_button(), "Order: Done", _shown(menu, false))
	check(app._song_label.text.contains("×2"), "the song shows ×2: " + app._song_label.text)
	var heard := await _parts_played(5)
	check(heard == [0, 0, 1, 0, 0], "the song plays as ordered: %s" % [heard])
	await _stop()

	# Endless leaves out only a part called Intro.
	await _open_part(0)
	await press(button(app._part_menu, "Intro"), "Intro", _named(0, "Intro"))
	await press(button(app, "Order ✎"), "Order ✎", _shown(menu))
	await press(menu._endless, "Endless", func() -> bool: return app._settings.endless)
	await press(menu.get_ok_button(), "Order: Done", _shown(menu, false))
	heard = await _parts_played(5)
	check(heard == [0, 0, 1, 1, 1], "Endless: the intro only once: %s" % [heard])
	await _stop()
	await _switch("endless", false)
	await _settings_close()
	heard = await _parts_played(4)
	check(heard == [0, 0, 1, 0], "not endless: the intro again: %s" % [heard])
	await _stop()


## Plays the song: which part sounds in each stretch of 4 bars.
func _parts_played(n: int) -> Array:
	await press(app._song_button, "▶ Song", func() -> bool: return app._loop.playing >= 0)
	var heard := []
	await hear(2 * BAR)
	for _i in n:
		heard.append(app._loop.playing)
		await hear(4 * BAR)
	return heard


## The song `name` is in the looper, complete.
func _opened(name: String) -> Callable:
	return func() -> bool: return app._song.name == name and not _no_parts() and not app._song.is_loading()


func _saved() -> Array:
	return Array(app._library.names())


func _open_songs() -> void:
	await press(button(app, "Songs"), "Songs", _shown(app._songs_menu))


func _songs() -> void:
	var menu: AcceptDialog = app._songs_menu
	await _open_songs()
	await press(menu.get_ok_button(), "Songs: Close", _shown(menu, false))
	await _open_songs()
	await type(menu._edit, "song name", "One", false)
	await press(button(menu, "Save"), "Save", func() -> bool: return _saved() == ["One"])
	await _open_songs()
	await type(menu._edit, "song name", "Two")
	check(await until(func() -> bool: return _saved().size() == 2), "song name and Enter saves: %s" % [_saved()])
	# Saving over another song asks first.
	await _open_songs()
	await type(menu._edit, "song name", "One", false)
	await press(button(menu, "Save"), "Save over", _shown(app._confirm))
	await press(app._confirm.get_ok_button(), "Replace", func() -> bool: return app._msg.text == "Saved: \"One\"")

	var bars: int = app._bars(0)
	await _delete_part_of_song()
	await _open_songs()
	await press(button(menu, "One"), "open One", _shown(app._confirm))
	await press(app._confirm.get_ok_button(), "Open",
		func() -> bool: return app._song.order == [0, 1] and app._bars(0) == bars and not app._song.is_loading())
	check(app._song.entries() == [[0, 2], [1, 1]], "the song has its order back: %s" % [app._song.entries()])
	check(app._name(0) == "Intro", "and its names: " + app._name(0))
	await press(app._song_button, "▶ Song", _is("playing", 0))
	await fade_away()
	check(level(await hear(BAR)) > LOUD, "an opened song sounds")
	await _stop()

	await _open_songs()
	var row: Button = button(menu, "Two")
	await press(row.get_parent().get_child(1), "✕ of a song", _shown(app._confirm))
	await press(app._confirm.get_ok_button(), "Delete the song", func() -> bool: return _saved() == ["One"])
	var path := OS.get_user_data_dir().path_join("song.wav")
	app._exporter.path = path
	await _open_songs()
	guitar.player_speed(20.0)
	await press(menu._export, "Export song", func() -> bool: return app._msg.text == "Exported: song.wav", 0.0, 60.0)
	guitar.player_speed(SPEED)
	_check_wav(path, 12 * BAR)


func _delete_part_of_song() -> void:
	await _stop()
	await press(app._parts._part_buttons[0], "tap a part", _is("playing", 0))
	await press(app._delete_button, "✕ Delete", func() -> bool: return app._song.order == [1])


## A finished song: verse and chorus twice, written by the test.
func _import() -> void:
	var tune := PackedFloat32Array()
	for part in [_verse, _chorus, _verse, _chorus]:
		tune.append_array(times(part, 2.0))
	var path := OS.get_user_data_dir().path_join("Tune.wav")
	_write_wav(path, tune)
	app._importer.path = path
	var dialog: ConfirmationDialog = app._importer._dialog
	await _choose_import(dialog)
	await press(dialog.get_cancel_button(), "Import: Cancel", _shown(dialog, false))
	check(_saved() == ["One"], "Cancel imports nothing")

	await _choose_import(dialog)
	await type(dialog._edit, "import name", "Whole", false)
	await press(dialog.get_ok_button(), "As one song", _shown(app._confirm), 0.0, 20.0)
	await press(app._confirm.get_ok_button(), "Open", _opened("Whole"), 0.0, 20.0)
	check(absi(app._bars(0) - 32) <= 1, "as one song it is one loop of 32 bars: %d" % app._bars(0))

	await _choose_import(dialog)
	var found: int = dialog.sections().size()
	check(found >= 2, "sections are found: %d" % found)
	await _preview(dialog)
	await _import_menu(dialog)
	await type(dialog._edit, "import name", "Pieces", false)
	await press(dialog._parts_button, "As parts", _shown(app._confirm), 0.0, 20.0)
	await press(app._confirm.get_ok_button(), "Open", _opened("Pieces"), 0.0, 20.0)
	await press(app._song_button, "▶ Song", func() -> bool: return app._loop.playing >= 0)
	await fade_away()
	check(level(await hear(BAR)) > LOUD, "an imported song sounds")
	await _stop()
	await _open_songs()
	await press(button(app._songs_menu, "One"), "open One", _shown(app._confirm))
	await press(app._confirm.get_ok_button(), "Open", _opened("One"))


func _choose_import(dialog: Window) -> void:
	await _open_songs()
	await press(button(app._songs_menu, "Import a song (WAV, MP3) …"), "Import", _shown(dialog), 0.0, 60.0)


## ▶ of a section plays it.
func _preview(dialog: Window) -> void:
	await fade_away()
	var rows: Array = dialog._list.get_children()
	await press(rows[0].get_child(1), "▶ of a section", func() -> bool: return guitar.player_loudness() > LOUD)


## Tapped, a section can get another name, alone or with those like it, or be joined with the next.
func _import_menu(dialog: Window) -> void:
	var sections: Array = dialog.sections()
	var names := func() -> Array: return dialog.sections().map(func(s: Dictionary) -> String: return s.name)
	var section := func() -> Button: return dialog._list.get_child(0).get_child(0)
	var alike := sections.filter(func(s: Dictionary) -> bool: return s.group == sections[0].group).size()
	check(alike > 1, "the verse is found twice: %s" % [names.call()])
	await press(section.call(), "a section", _shown(dialog._menu))
	await _choose(dialog._menu, "Bridge")
	check(names.call().count("Bridge") == alike, "all alike are renamed: %s" % [names.call()])
	await press(section.call(), "a section", _shown(dialog._menu))
	await _choose(dialog._menu, "Rename all %d that sound like it" % alike)
	await _choose(dialog._menu, "Solo")
	check(names.call().count("Solo") == 1 and names.call()[0] == "Solo", "only this one: %s" % [names.call()])
	var before: int = dialog.sections().size()
	await press(section.call(), "a section", _shown(dialog._menu))
	await _choose(dialog._menu, "Join with the next section")
	check(dialog.sections().size() == before - 1, "joined: %s" % [names.call()])


## Takes the entry `text` of an open menu.
func _choose(menu: PopupMenu, text: String) -> void:
	for i in menu.item_count:
		if menu.get_item_text(i) == text:
			menu.set_focused_item(i)
			await key(KEY_ENTER)
			await frames(3)
			return
	check(false, "the menu has no \"%s\"" % text)


static func _write_wav(path: String, sound: PackedFloat32Array) -> void:
	var data := PackedByteArray()
	data.resize(2 * sound.size())
	for i in sound.size():
		data.encode_s16(2 * i, int(clampf(3.0 * sound[i], -1.0, 1.0) * 32767.0))
	var wav := AudioStreamWAV.new()
	wav.format = AudioStreamWAV.FORMAT_16_BITS
	wav.mix_rate = RATE
	wav.data = data
	wav.save_to_wav(path)


# --- Settings ---------------------------------------------------------------------------------------------

func _volume(slot: int, gain: float) -> void:
	await _open_part(slot)
	await slide(app._part_menu._volume, "part volume", gain)
	await press(app._part_menu.get_ok_button(), "Part: Close", _shown(app._part_menu, false))


## The click, and the fade on Stop.
func _playing_settings() -> void:
	await _stop()
	await fade_away()
	await _volume(0, 0.0)
	await press(app._parts._part_buttons[0], "tap a part", _is("playing", 0))
	await fade_away()
	check(level(await hear(BAR)) < QUIET, "no click without the setting")
	await _switch("metronome", true)
	await _settings_close()
	check(level(await hear(BAR)) > LOUD, "the click is heard while a part plays")
	await _switch("metronome", false)
	await _settings_close()
	await hear(0.5)
	check(level(await hear(BAR)) < QUIET, "and gone again")
	await _volume(0, 1.0)

	await _switch("fade_out", true)
	await _settings_close()
	await fade_away()
	await press(app._song_button, "■ Stop fades", _is("fading", true))
	var sound := await hear(4.5)
	check(level(sound, 0.5, 1.5) > LOUD, "it still sounds after a second")
	check(not app._loop.fading, "and ends after 4 seconds")
	await press(app._song_button, "▶ Song", func() -> bool: return app._loop.playing >= 0)
	await press(app._song_button, "■ Stop fades", _is("fading", true))
	await press(app._song_button, "■ Stop again", func() -> bool: return not app._sounds(), 0.0, 0.2)
	await _switch("fade_out", false)
	await _settings_close()


func _pedal() -> void:
	var actions := {
		"pedal_play": func() -> bool: return app._loop.playing == 0,
		"pedal_layer": func() -> bool: return app._is_layering(),
		"pedal_next": func() -> bool: return app._loop.queued == 1 or app._loop.playing == 1,
		"pedal_record": func() -> bool: return app._take == "listening",
	}
	check(actions.size() == app._pedal.ACTIONS.size(), "every pedal action has a test")
	await _by_foot(actions)
	await _settings_open()
	await _new_key("pedal_play", KEY_A)
	await _new_key("pedal_next", KEY_B)
	await _new_key("pedal_layer", KEY_D)
	await _new_key("pedal_record", KEY_PAGEUP)
	await _new_key("pedal_record", KEY_ESCAPE, KEY_PAGEUP)
	await _new_key("pedal_record", KEY_A)
	check(app._settings.pedal_play == KEY_NONE, "a key does one thing: the action that had it has none")
	await _new_key("pedal_play", KEY_C)
	await _settings_close()
	await _by_foot(actions)


func _new_key(action: String, code: Key, want := KEY_NONE) -> void:
	var b: Button = app._settings_menu._controls[action]
	await press(b, action + ": change", func() -> bool: return b.text == "Press a key …")
	await key(code)
	check(app._settings[action] == (want if want != KEY_NONE else code), "%s has its key" % action)


func _by_foot(actions: Dictionary) -> void:
	await _stop()
	for action in actions:
		check(not actions[action].call(), action + ": already so")
		await key(app._settings[action])
		check(await until(actions[action]), "%s by key %s" % [action, OS.get_keycode_string(app._settings[action])])
		if action == "pedal_layer":
			await key(app._settings[action])
			check(await until(_has_layers(1)), "the pedal ends the layer")
			await press(app._undo_button, "↶ Undo", _has_layers(0))
	await play(times(_verse, 2.0))
	var parts: int = app._song.order.size()
	await key(app._settings.pedal_record)
	check(await until(func() -> bool: return app._song.order.size() == parts + 1 and app._take == "", 15.0),
		"the pedal ends the take")
	await press(app._delete_button, "✕ Delete", func() -> bool: return app._song.order.size() == parts)


## Everything is as it was left: after the audio broke off, and after the app was closed.
func _restart() -> void:
	await _volume(0, 0.5)
	await _switch("quantize", false)
	await _settings_close()
	await _effects_open()
	await _fader("room", 0.8)
	await press(app._effects.on_switch, "Effects off", func() -> bool: return not app._effects.on_switch.button_pressed)
	await _effects_close()
	await hear(1.0)
	var before := _state()
	for how in ["the audio", "the app"]:
		if how == "the audio":
			app._save_session()
			guitar.start()
		else:
			await close_app()
			await _start()
		check(await until(func() -> bool: return app._song.order.size() == 2 and not app._song.is_loading()),
			"the parts are back after %s started again" % how)
		await frames(20)
		check(str(_state()) == str(before), "after %s started again: %s, not %s" % [how, _state(), before])
		check(is_equal_approx(guitar.get_knob("room"), before.knobs.room), "the engine has the knobs")
		check(guitar.get_knob("effects") == 0.0, "the effects stay off")
		await press(app._song_button, "▶ Song", _is("playing", 0))
		await fade_away()
		check(level(await hear(BAR)) > LOUD / 2.0, "the parts sound after %s started again" % how)
		await _stop()
	await _switch("quantize", true)
	await _settings_close()


func _state() -> Dictionary:
	return {"settings": app._settings.duplicate(), "knobs": app._effects.values(), "song": app._song.entries(),
		"names": [app._name(0), app._name(1)], "bars": Array(app._loop.slot_bars),
		"gain": snappedf(app._gain(0), 0.01), "title": app._song.name}


## The settings for how a take is cut, each on a first part.
func _take_settings() -> void:
	await _alone()
	await _switch("repeats", false)
	await _settings_close()
	await _record(times(_verse, 2.0))
	check(app._bars(0) == 8, "repeats off: both passes stay, 8 bars: %d" % app._bars(0))
	await _alone()
	await _switch("repeats", true)

	await _meter("2/4", 2)
	await _settings_close()
	await _record(times(_verse, 3.1))
	check(app._loop.beats_per_bar == 2 and app._bars(0) == 8, "in 2/4 it is 8 bars: %d" % app._bars(0))
	await _alone()
	await _meter("4/4", 4)

	# The range is where the beat is looked for first: the same strums are slow quarters or fast ones.
	var eighths := strummed([G, G, D, D, EM, EM, C, C], 2.0 * BPM)
	await _number("min_bpm", 170)
	check(app._settings.max_bpm == 170.0, "the fastest tempo goes along: %s" % app._settings.max_bpm)
	await _number("max_bpm", 90)
	check(app._settings.min_bpm == 90.0, "the slowest tempo goes along: %s" % app._settings.min_bpm)
	for tempo in [[40, 100, 60], [170, 300, 240], [80, 160, 120]]:
		var order := ["max_bpm", "min_bpm"] if tempo[0] > app._settings.max_bpm else ["min_bpm", "max_bpm"]
		for key_ in order:
			await _number(key_, tempo[0] if key_ == "min_bpm" else tempo[1])
		await _settings_close()
		await _record(times(eighths if tempo[2] == 240 else _verse, 3.1))
		check(absf(app._loop.bpm - tempo[2]) < 3.0, "tempo from %d to %d: %.0f BPM, not %d" % [
			tempo[0], tempo[1], app._loop.bpm, tempo[2]])
		await _alone()

	await _switch("quantize", false)
	await _settings_close()
	await _record(times(_verse, 0.84))
	check(absf(_loop_s() - 6.72) < 0.7, "not rounded: %.2f s as played" % _loop_s())
	await _alone()
	await _switch("quantize", true)

	await _number("take_minutes", 1)
	await _switch("repeats", false)
	await _settings_close()
	guitar.player_speed(12.0)
	await _record(times(_verse, 9.0))
	guitar.player_speed(SPEED)
	check(_loop_s() > 45.0 and _loop_s() < 63.0, "of 72 s the last minute is kept: %.0f s" % _loop_s())
	await _alone()
	await _number("take_minutes", 10)
	await _switch("repeats", true)
	await _settings_close()


func _loop_s() -> float:
	return app._bars(0) * app._loop.beats_per_bar * 60.0 / app._loop.bpm


func _meter(text: String, beats: int) -> void:
	var meter: OptionButton = app._settings_menu._controls.beats_per_bar
	await press(meter, "Time signature", _shown(meter.get_popup()))
	await _choose(meter.get_popup(), text)
	check(app._settings.beats_per_bar == beats and meter.text == text, "%s: %s" % [text, app._settings.beats_per_bar])


## Without parts, in the settings.
func _alone() -> void:
	if not _no_parts():
		await _delete_all()
	await _settings_open()


func _measure(what: String, says: String) -> void:
	var dialog: AcceptDialog = app._latency_dialog
	await press(dialog._measure, what, func() -> bool:
		return not dialog._measure.disabled and dialog._status.text.contains(says), 0.0, 20.0)


func _close_latency() -> void:
	await press(app._latency_dialog.get_ok_button(), "Headphone delay: Close", _shown(app._latency_dialog, false))


func _plug(headphones: Variant) -> void:
	check(guitar.publish("fx.control", JSON.stringify({"kind": "headphones", "connected": headphones})), "headphones")


## Measured by the tones, kept for the devices, and used: the count-in records whole bars, cut that much later.
func _latency() -> void:
	await _alone()
	await _number("bpm", 100)
	await _switch("fallback", true)
	await _settings_close()
	await _plug(null)
	await frames(20)
	check(not app._measure_button.visible, "without headphones it doesn't ask to measure")
	await _plug(true)
	check(await until(func() -> bool: return app._measure_button.visible), "with headphones it asks to measure")
	var before := await _place_of_take()
	await press(app._measure_button, "Measure the headphone delay", _shown(app._latency_dialog))
	await _measure("Measure, unheard", "not heard clearly")
	check(app._latency.is_empty() and guitar.get_knob("latency_ms") == 0.0, "no guess: %s" % app._latency)
	for ms in [800.0, 200.0]:
		guitar.player_echo(3.0 if ms == 200.0 else 0.2, ms)
		await _measure("Measure %d ms" % ms, "Delay: %d ms" % ms)
		check(await until(func() -> bool: return absf(guitar.get_knob("latency_ms") - ms) < 1.0),
			"%d ms: the engine has %s" % [ms, guitar.get_knob("latency_ms")])
	guitar.player_echo(0.0, 0.0)
	await create_timer(1.5).timeout
	check(guitar.input_clipped() > 0, "the last tones were too loud for the microphone")
	check(not app._info.text.contains("clips"), "no hint about the guitar for them: %s" % app._info.text)
	var loud := PackedFloat32Array()
	loud.resize(100)
	loud.fill(1.2)
	guitar.player_play(loud)
	check(await until(func() -> bool: return app._info.text.contains("clips")), "a guitar too loud gets the hint")
	check(app._latency_dialog._status.text.contains("800, 200 ms"), app._latency_dialog._status.text)
	await _close_latency()
	check(not app._measure_button.visible, "once measured it doesn't ask again")
	var saved := {}
	Settings.restore({}, {}, saved)
	check(str(saved) == str(app._latency) and saved.size() == 1, "it is saved: %s" % saved)
	var moved := fposmod(before - await _place_of_take(), 600.0)
	check(absf(moved - 200.0) < 15.0, "the take is cut 200 ms later: %d ms" % moved)
	await _switch("fallback", false)
	check(app._settings_menu._delay.text.contains("200 ms"), app._settings_menu._delay.text)
	await press(button(app._settings_menu, "Measure …"), "Measure again", _shown(app._latency_dialog))
	await _close_latency()


## Where in its beat, in ms, a take of one pulse on every beat plays them, against when they were played.
func _place_of_take() -> float:
	var beat := int(0.6 * RATE)
	var pulses := PackedFloat32Array()
	pulses.resize(beat * 7)
	for k in 7:
		for i in 200:
			pulses[k * beat + i] = 0.4 * sin(i * 0.3)
	await fade_away()
	await press(app._rec, "● counts in", _is("counting_in", true))
	check(await until(func() -> bool: return guitar.player_loudness() > LOUD), "the count-in clicks")
	check(await until(func() -> bool: return app._loop.recording >= 0), "then it records")
	check(is_equal_approx(app._loop.bpm, 100.0), "in the fallback tempo: %.0f" % app._loop.bpm)
	var played := guitar.player_play(pulses) as int
	await until(guitar.player_done, 60.0)
	await press(app._rec, "■ Done", func() -> bool: return app._bars(0) > 0 and app._loop.recording < 0, 0.0, 15.0)
	await fade_away()
	var sound := await hear(4.8)
	var at := posmod(heard_from + loudest(sound) - played, beat) * 1000.0 / RATE
	await _alone()
	await _settings_close()
	return at


## The button goes round the connected microphones; the parts stay, and each microphone has its own latency.
func _mics() -> void:
	await _alone()
	await _settings_close()
	await _record(times(_verse, 2.0))
	await _stop()
	await _plug(true)
	app._on_latency(300.0)
	for mic in [["usb", "Mic: USB"], ["headset", "Mic: headset"], ["builtin", "Mic: built-in"]]:
		await press(app._mic_button, mic[1], func() -> bool:
			return guitar.mic_source() == mic[0] and app._mic_button.text == mic[1])
		check(app._settings.mic_source == mic[0], "it is kept: %s" % app._settings.mic_source)
		check(await until(func() -> bool: return app._song.order.size() == 1 and not app._is_busy()), "the part is back")
		var want := 300.0 if mic[0] == "builtin" else 0.0
		check(await until(func() -> bool: return is_equal_approx(guitar.get_knob("latency_ms"), want)),
			"%s: its own latency, %s" % [mic[0], guitar.get_knob("latency_ms")])
		check(await until(func() -> bool: return app._measure_button.visible == (want == 0.0)), "%s: asks to measure only when needed" % mic[0])
	await press(app._mic_button, "Mic: USB", func() -> bool: return guitar.mic_source() == "usb")


func _defaults() -> void:
	await _switch("monitor", true)
	await press(button(app._settings_menu, "Restore defaults"), "Restore defaults",
		func() -> bool: return str(app._settings) == str(Settings.DEFAULTS))
	for key_ in app._settings_menu._controls:
		var c: Control = app._settings_menu._controls[key_]
		if c is CheckButton:
			check(c.button_pressed == Settings.DEFAULTS[key_], "the switch shows the default: " + key_)
	check(await until(func() -> bool: return guitar.mic_source() == "builtin"), "the built-in microphone is back")
	check(not app._latency.is_empty(), "what was measured stays")
	for knob in app._effects.values():
		var r: PackedFloat32Array = guitar.knob_range(knob)
		check(absf(guitar.get_knob(knob) - r[2]) <= 0.006 * (r[1] - r[0]), "%s is back: %s, not %s" % [
			knob, guitar.get_knob(knob), r[2]])
	await _settings_close()
	await fade_away()
	check(level(await hear(2.0, _verse.slice(0, 2 * RATE))) < QUIET, "the guitar is silent again")
