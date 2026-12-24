extends SceneTree
## Checks the screens without sound: every script loads, every dialog fits a phone the first time it opens, and
## the buttons that matter do something. `./build.sh test` runs it and wants the last line, "UI tests: ok":
## a script error ends a check early without failing the program.

const SCREEN := Vector2i(720, 1280)
const SECTION := {"name": "Verse", "group": 0, "start": 0.0, "end": 8.0, "bars": 4}
const SONG := {"bpm": 116.0, "seconds": 187.0, "sections": [SECTION, SECTION, SECTION]}
var _guitar := FakeGuitar.new()
var _failures := 0


## Stands in for `GuitarNode`: remembers what it was asked to do.
class FakeGuitar extends Node:
	signal imported(song: Dictionary, error: String)
	signal latency_measured(ms: float, error: String)
	signal pitch(freq: float, clarity: float)
	var calls := []
	var problem := ""

	func part_names() -> PackedStringArray: return ["Intro", "Verse", "Chorus", "Bridge", "Solo"]
	func import_parts_problem() -> String: return problem
	func import_sections(_sections: Array) -> void: pass
	func import_close() -> void: calls.append(["import_close"])
	func save_song(_dir: String, _name: String) -> String: return "disk full"
	func backing_stop() -> void: pass
	func retake(slot: int) -> void: calls.append(["retake", slot])
	func undo() -> void: calls.append(["undo"])
	func redo() -> void: calls.append(["redo"])
	func layer() -> void: calls.append(["layer"])
	func headphones() -> bool: return false
	func take() -> void: calls.append(["take"])
	func loop_command(command: String, name: String) -> void: calls.append([command, name])
	func trim_take(slot: int, first: int, last: int) -> void: calls.append(["trim", slot, first, last])


## The songs on disk, with an arrangements.cfg that can't be written.
class BrokenLibrary extends "res://library.gd":
	var marks := []

	func names() -> PackedStringArray: return []
	func _mark_session(kept: bool) -> void: marks.append(kept)
	func _store(_section: String, _name: String, _with: Song) -> String: return "disk full"


func _initialize() -> void:
	root.add_child(_guitar)
	_run()


func _run() -> void:
	await process_frame
	# Headless, the first frame puts the window back to 64 x 64.
	root.size = SCREEN
	_scripts_load()
	_dropouts()
	await _import_dialog()
	await _part_menu()
	await _song_menu()
	await _songs_menu()
	await _other_dialogs()
	await _looper_buttons()
	_copying()
	_loading_a_song()
	await _failed_saves()
	print("UI tests: ok" if _failures == 0 else "UI tests: %d failed" % _failures)
	quit(mini(_failures, 1))


func _scripts_load() -> void:
	for file in DirAccess.get_files_at("res://"):
		if file.get_extension() == "gd":
			var script: GDScript = load("res://" + file)
			_check(script != null and script.can_instantiate(), "%s loads" % file)


func _dropouts() -> void:
	var tells := func(bad: Callable) -> bool:
		var dropouts: RefCounted = preload("res://dropouts.gd").new()
		var count := 0
		var told := false
		for tenth in 300:
			count += 3 if bad.call(tenth / 10) else 0
			told = dropouts.update(count, 0.1) or told
		return told
	_check(tells.call(func(_s: int) -> bool: return true), "dropouts all the time are too many")
	_check(not tells.call(func(s: int) -> bool: return s < 3), "those at the start don't count")
	_check(not tells.call(func(s: int) -> bool: return s % 5 == 0), "nor do single ones")


func _import_dialog() -> void:
	var dialog: ConfirmationDialog = preload("res://import_dialog.gd").new()
	dialog.setup(_guitar)
	root.add_child(dialog)
	var open := func() -> void: dialog.open("Tune", SONG.duplicate(true))
	_guitar.problem = "There are 11 different parts; the looper holds 8. Join some, or give them the same name."
	await _fits("Import, not as parts", dialog, open)
	_check(_button(dialog, "As parts").disabled, "As parts is off when the song has a problem")
	_guitar.problem = ""
	await _press(dialog, open, "As parts", dialog.as_parts, ["Tune"])
	await _press(dialog, open, "As one song", dialog.one_song, ["Tune"])
	await _press(dialog, open, "Cancel", dialog.given_up, [])
	open.call()
	dialog._join(0)
	var names: Array = dialog._song.sections.map(func(s: Dictionary) -> String: return s.name)
	_check(names == ["Verse 2", "Verse"], "joined sections are a part of their own: %s" % [names])
	dialog.hide()
	dialog.free()


func _part_menu() -> void:
	var menu: AcceptDialog = preload("res://part_menu.gd").new()
	menu.setup(_guitar)
	root.add_child(menu)
	var open := func() -> void: menu.open(2, "Riff", 1.0, 100.4, 8, 0)
	await _fits("Part", menu, open)
	await _press(menu, open, "Chorus", menu.name_changed, [2, "Chorus"])
	await _press(menu, open, "OK", menu.name_changed, [2, "Riff"])
	await _press(menu, open, "Trim …", menu.trim, [2])
	open.call()
	_check(menu.title == "Edit Riff" and menu._retime.disabled, "the parts have this tempo already")
	menu._tempo.value += 5
	var tempos := []
	menu.tempo_chosen.connect(func(slot: int, bpm: int) -> void: tempos.append([slot, bpm]))
	menu._retime.pressed.emit()
	_check(tempos == [[2, 105]] and not menu.visible, "the tempo chosen: %s" % [tempos])
	menu.open(2, "Riff", 1.0, 100.4, 8, 1)
	_check(menu._trim.disabled and menu._trim.text.contains("layers"), "a part with layers can't be trimmed")
	await _press(menu, open, "↻ Record again", menu.retake, [2])
	await _press(menu, open, "✕ Delete", menu.delete, [2])
	await _press(menu, open, "Export as WAV …", menu.export, [2])
	var volumes := []
	menu.volume.connect(func(slot: int, gain: float) -> void: volumes.append([slot, gain]))
	menu.open(2, "Riff", 0.02, 100.4, 1, 0)
	_check(menu._trim.disabled, "one bar can't be trimmed")
	_check(volumes.is_empty(), "opening a part leaves its volume: %s" % [volumes])
	menu._volume.value = 0.5
	_check(volumes == [[2, 0.5]], "the slider sets the volume: %s" % [volumes])
	menu.free()


func _song_menu() -> void:
	var song := preload("res://song.gd").new()
	for slot in 8:
		song.add(slot)
	var menu: AcceptDialog = preload("res://song_menu.gd").new()
	menu.setup(song, func(slot: int) -> String: return "Part %d" % slot)
	root.add_child(menu)
	var open := func() -> void: menu.open(true)
	await _fits("Song order", menu, open)
	await _press(menu, open, "+ Part 3", menu.changed, [])
	_check(song.entries().back() == [3, 1], "+ Part 3 puts it at the end of the song")
	menu.free()


func _songs_menu() -> void:
	var menu: AcceptDialog = preload("res://songs_menu.gd").new()
	root.add_child(menu)
	var open := func() -> void: menu.open("Mine", false, ["Old"])
	await _fits("Songs", menu, open)
	await _press(menu, open, "Save", menu.save_requested, ["Mine"])
	await _press(menu, open, "Old", menu.open_requested, ["Old"])
	await _press(menu, open, "✕", menu.delete_requested, ["Old"])
	await _press(menu, open, "Export song as WAV …", menu.export_requested, [])
	await _press(menu, open, "Import a song (WAV, MP3) …", menu.import_requested, [])
	menu.free()


func _other_dialogs() -> void:
	var settings: AcceptDialog = preload("res://settings_menu.gd").new()
	settings.setup(preload("res://settings.gd").DEFAULTS.duplicate())
	root.add_child(settings)
	settings.show_mics(["builtin", "x"], ["system default", "A USB microphone with quite a long name, as some of them have"])
	settings.mic_chosen.connect(func(source: String) -> void: settings._settings.mic_source = source)
	settings._mic.item_selected.emit(1)
	settings.refresh()
	_check(settings._mic.selected == 1, "the microphone chosen is shown")
	settings.show_mics(["builtin"], ["system default"])
	_check(settings._mic.selected == 0, "the default is shown while the one chosen is not connected")
	settings.show_mics(["builtin", "x"], ["system default", "A USB microphone with quite a long name, as some of them have"])
	await _fits("Settings", settings, settings.open)
	await _press(settings, settings.open, "Delete all parts", settings.delete_all, [])
	await _press(settings, settings.open, "Measure …", settings.measure_delay, [])
	await _press(settings, settings.open, "Restore defaults", settings.restore_defaults, [])
	_one_key_at_a_time(settings)
	settings.free()

	var latency: AcceptDialog = preload("res://latency_dialog.gd").new()
	latency.setup(_guitar)
	root.add_child(latency)
	await _fits("Sound delay", latency, latency.open.bind(true))
	await _press(latency, latency.open.bind(false), "Measure", latency.start_requested, [])
	_guitar.latency_measured.emit(-1.0, "")
	await _fits("Sound delay, not heard", latency, func() -> void: latency.popup_centered(Vector2i(640, 560)))
	latency.free()

	var trim: ConfirmationDialog = preload("res://trim_dialog.gd").new()
	trim.setup(_guitar, 2, "Riff", 0, 4, 8, 4, false)
	root.add_child(trim)
	await _fits("Trim", trim, func() -> void: trim.popup_centered_clamped(Vector2i(640, 350), 0.95))
	trim.popup_centered_clamped(Vector2i(640, 350), 0.95)
	_guitar.calls.clear()
	_button(trim, "Apply and play").pressed.emit()
	_check(_guitar.calls == [["trim", 2, 0, 4]], "Apply and play trims: %s" % [_guitar.calls])

	var tuner: AcceptDialog = preload("res://tuner_dialog.gd").new()
	tuner.setup(_guitar)
	root.add_child(tuner)
	await _fits("Tuner", tuner, tuner.open)
	tuner.open()
	for heard in [[82.41, "E2", "In tune"], [108.0, "A2", "Too low"], [150.0, "D3", "Too high"], [329.0, "E4", "In tune"]]:
		for _i in 5:
			_guitar.pitch.emit(heard[0], 0.95)
		_guitar.pitch.emit(heard[0] * 2.0, 0.95)
		_guitar.pitch.emit(200.0, 0.5)
		_check(tuner._string == heard[1] and tuner._advice.text.begins_with(heard[2]), "%s Hz: %s, %s" % [
			heard[0], tuner._string, tuner._advice.text])
	_check(tuner.note_name(440.0) == "A4" and tuner.note_name(82.41) == "E2", "notes have their names")
	tuner.free()

	var metronome: Control = preload("res://metronome.gd").new()
	metronome.setup(_guitar, 120.0)
	root.add_child(metronome)
	var chosen := []
	metronome.tempo_chosen.connect(func(bpm: float) -> void: chosen.append(bpm))
	for at in [0, 5000, 5600, 6200, 6800]:
		metronome.tap(at)
	_check(chosen == [100.0], "four taps 0.6 s apart are 100 BPM: %s" % [chosen])
	for late in [[0.0, "IN_TIME"], [30.0, "BIT_LATE"], [80.0, "LATE"], [-30.0, "BIT_EARLY"], [-80.0, "EARLY"]]:
		_check(metronome.color_of(late[0]) == metronome.get(late[1]), "%s ms: %s" % late)
	metronome.free()


func _one_key_at_a_time(settings: AcceptDialog) -> void:
	var buttons := preload("res://pedal.gd").ACTIONS.keys().map(func(a: String) -> Button: return settings._controls[a])
	buttons[0].pressed.emit()
	buttons[1].pressed.emit()
	var waiting := buttons.map(func(b: Button) -> bool: return b.is_processing_input())
	_check(waiting == [false, true, false, false], "only the key tapped last waits: %s" % [waiting])


func _copying() -> void:
	var exporter := preload("res://exporter.gd")
	var from := OS.get_user_data_dir().path_join("ui_test_from.bin")
	var to := OS.get_user_data_dir().path_join("ui_test_to.bin")
	var bytes := PackedByteArray()
	bytes.resize(exporter.COPY_BYTES + 7)
	bytes.fill(42)
	var file := FileAccess.open(from, FileAccess.WRITE)
	file.store_buffer(bytes)
	file.close()
	_check(exporter.copy(from, to) == "", "a file is copied")
	_check(FileAccess.get_file_as_bytes(to) == bytes, "the copy is the same")
	_check(exporter.copy(from, to.path_join("nowhere")) != "", "a copy that can't be written is an error")
	_check(exporter.copy(from + ".missing", to) != "", "a missing source is an error")
	_check(FileAccess.get_file_as_bytes(to) == bytes, "a failed copy leaves the file that was there")
	bytes.fill(7)
	file = FileAccess.open(from, FileAccess.WRITE)
	file.store_buffer(bytes)
	file.close()
	_check(exporter.copy(from, to) == "", "a file is replaced")
	_check(FileAccess.get_file_as_bytes(to) == bytes, "the new file is there")
	_check(not FileAccess.file_exists(to + ".saving"), "nothing else is left behind")
	var mine := FileAccess.open(to + ".saving", FileAccess.WRITE)
	mine.store_string("mine")
	mine.close()
	_check(exporter.copy(from, to) == "", "a file is replaced beside a file of that name")
	_check(FileAccess.get_file_as_string(to + ".saving") == "mine", "a file of the player's stays as it was")
	_check(not FileAccess.file_exists(to + ".saving2"), "nothing else is left behind then either")
	for path in [from, to, to + ".saving"]:
		DirAccess.remove_absolute(path)


## The arrangement on disk and the loops may differ, e.g. when the app was stopped between writing the two.
func _loading_a_song() -> void:
	var song := preload("res://song.gd").new()
	song.begin_loading({"order": [2, 5, 0], "song": [[5, 2], [2, 1]]}, "Old", [0, 1, 2])
	for slot in [0, 1]:
		song.loaded(slot)
		_check(song.is_loading(), "a loop is still on its way")
	song.loaded(2)
	_check(not song.is_loading(), "the song is there without the loop it doesn't have")
	_check(song.order == [2, 0, 1], "a loop the order doesn't know comes last: %s" % [song.order])
	_check(song.entries() == [[2, 1]], "only parts with a loop play: %s" % [song.entries()])


func _failed_saves() -> void:
	var song := preload("res://song.gd").new()
	var library := BrokenLibrary.new(_guitar, song)
	song.add(0)
	library.save_session()
	_check(library.marks.is_empty(), "a failed save keeps the last session: %s" % [library.marks])
	song.clear()
	library.save_session()
	_check(library.marks == [false], "an empty session is not restored: %s" % [library.marks])

	var importer: Node = preload("res://importer.gd").new()
	root.add_child(importer)
	importer.setup(_guitar, library, {})
	importer._dialog._song = SONG.duplicate(true)
	var name := "ui_test %d" % OS.get_process_id()
	var folder := library.songs_dir().path_join(name)
	DirAccess.make_dir_recursive_absolute(folder)
	FileAccess.open(folder.path_join("song.json"), FileAccess.WRITE).close()
	var saved := []
	importer.saved.connect(func(n: String) -> void: saved.append(n))
	_guitar.calls.clear()
	importer._save(name, func(_dir: String, _name: String) -> Dictionary:
		return {"error": "", "song": PackedInt32Array([0, 2])})
	await process_frame
	_check(importer._dialog.visible and importer._dialog._problem.visible, "the review is open again, with the error")
	_check(saved.is_empty() and _guitar.calls.is_empty(), "the import goes on: %s %s" % [saved, _guitar.calls])
	_check(not DirAccess.dir_exists_absolute(folder), "no song without its arrangement stays")
	importer.free()


## The looper's buttons on the main screen, built without the rest of it: that would start the app.
func _looper_buttons() -> void:
	var main: Control = preload("res://main.gd").new()
	main.guitar = _guitar
	main._slot_names = PackedStringArray(["Verse", "Chorus"])
	main._loop = {"playing": 1, "undo": 0, "redo": 1, "slot_bars": PackedInt32Array([4, 8])}
	var pedal := VBoxContainer.new()
	pedal.size.x = SCREEN.x - 124
	root.add_child(pedal)
	main._build_looper(pedal)
	main._show_buttons()
	await process_frame
	await process_frame
	_check(pedal.size.x <= SCREEN.x - 124, "the looper's rows fit the pedal: %s" % pedal.size.x)
	var top := _button(pedal, "Edit").global_position.y
	var expected := {
		"↻ Retake": ["retake", 1], "✕ Delete": ["clear", "Chorus"], "↶ Undo": ["undo"], "↷": ["redo"],
		"● Record": ["take"], "+ Layer": ["layer"], "■ Stop": ["stop", ""],
	}
	for text in expected:
		var button := _button(pedal, text)
		_guitar.calls.clear()
		if button != null:
			button.pressed.emit()
		_check(_guitar.calls == [expected[text]], "%s asks for %s: %s" % [text, expected[text], _guitar.calls])
	for text in ["↻ Retake", "✕ Delete", "↶ Undo", "↷"]:
		_check(_button(pedal, text).global_position.y == top, "%s is in one row with Edit" % text)
	main._choices.show()
	_button(pedal, "+ Layer").pressed.emit()
	main._show_buttons()
	_check(main._choices.visible, "the cuts stay while no layer is recorded")
	main._loop = {"playing": 1, "layering": true, "slot_bars": PackedInt32Array([4, 8])}
	main._show_buttons()
	_check(_button(pedal, "■ Done") == main._layer_button and main._rec.disabled, "a layer is ended before anything else")
	_check(not main._choices.visible, "no other cut while a layer is recorded")
	main._loop = {"playing": -1, "fading": true}
	main._show_buttons()
	_check(_button(pedal, "■ Stop") != null, "a part fading out can be stopped")
	_check(_button(pedal, "✕ Delete") == null, "a part fading out is not there to delete")
	pedal.free()
	for unused in main.get_property_list():
		var value: Variant = main.get(unused.name) if unused.usage & PROPERTY_USAGE_SCRIPT_VARIABLE else null
		if is_instance_valid(value) and value is Node and value != _guitar and value.get_parent() == null:
			value.free()
	main.free()


# --- What the checks are made of --------------------------------------------------------------------------

func _check(ok: bool, what: String) -> void:
	if not ok:
		_failures += 1
		printerr("FAILED: ", what)


## Opens `dialog` twice: the first time, its texts were never laid out before.
func _fits(what: String, dialog: AcceptDialog, open: Callable) -> void:
	for time in ["first", "second"]:
		open.call()
		for frame in 3:
			await process_frame
		var place := Rect2i(dialog.position, dialog.size)
		_check(Rect2i(Vector2i.ZERO, SCREEN).encloses(place), "%s fits when opened the %s time: %s" % [what, time, place])
		var ok := dialog.get_ok_button().get_global_rect()
		_check(Rect2(Vector2.ZERO, dialog.size).encloses(ok), "%s shows its buttons the %s time: %s" % [what, time, ok])
		dialog.hide()
		await process_frame


## Opens `dialog`, presses the button `text`, and wants `answer` with exactly `values`.
func _press(dialog: Window, open: Callable, text: String, answer: Signal, values: Array) -> void:
	open.call()
	await process_frame
	var heard := []
	var hear := func(...args: Array) -> void: heard.append(args)
	answer.connect(hear)
	var button := _button(dialog, text)
	if button != null and not button.disabled:
		button.pressed.emit()
	answer.disconnect(hear)
	_check(heard == [values], "\"%s\" sends %s%s: %s" % [text, answer.get_name(), values, heard])
	dialog.hide()
	await process_frame


## The visible button that says `text`, also among the ones a dialog brings along; `null` without one.
func _button(parent: Node, text: String) -> Button:
	for child in parent.get_children(true):
		if child.is_queued_for_deletion() or (child is CanvasItem and not child.visible):
			continue
		if child is Button and child.text == text:
			return child
		var found := _button(child, text)
		if found != null:
			return found
	return null
