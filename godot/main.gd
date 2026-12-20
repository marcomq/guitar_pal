extends Control
## A flower that moves with the sound (flower.gdshader) above a pedal with the looper: two big buttons
## (● record; ▶ song, ■ stop while a loop plays), one button per recorded part (tap: play it next; hold: name
## or delete it) and the effect faders folded away. Everything else is under ⚙, saved in settings.cfg, with
## "back to default".
## The record button listens: tap, play, tap again whenever; the app finds the loop and plays it on in time.

const RECORD_AUDIO := "android.permission.RECORD_AUDIO"
const BINS := 64
const POINTS := 128
const PEDAL := Color(0.08, 0.42, 0.36)
const ALARM := Color(0.85, 0.15, 0.1)
const GOLD := Color(0.95, 0.75, 0.3)
const CREAM := Color(0.95, 0.93, 0.85)
## The flower's colour: idle, while recording, and while the howl guard holds a howl down.
const IDLE := Color(0.1, 0.55, 0.45)
const RECORDING := Color(0.9, 0.15, 0.1)
const HOWL := Color(0.9, 0.2, 0.75)
## Groups of [knob, label, unit]; unit "" shows 0..10.
const GROUPS := [
	["HALL", [
		["reverb_mix", "Mix", ""],
		["room", "Room", ""],
		["decay_s", "Length", "s"],
		["tone", "Tone", ""],
		["wood", "Wood", ""],
	]],
	["ECHO", [
		["echo_mix", "Mix", ""],
		["echo_ms", "Time", "ms"],
		["echo_feedback", "Repeat", ""],
	]],
	["", [
		["guard_strength", "Guard", ""],
		["output_gain_db", "Volume", "dB"],
		["loop_offset_ms", "Sync", "ms"],
	]],
]
const SLOT_COLORS := [
	Color(0.55, 0.75, 0.95), Color(0.4, 0.8, 0.45), Color(0.95, 0.75, 0.3), Color(0.8, 0.5, 0.9),
	Color(0.95, 0.45, 0.35), Color(0.4, 0.85, 0.85), Color(0.85, 0.85, 0.5), Color(0.75, 0.6, 0.5),
]
const METERS := [2, 3, 4, 5, 6, 7]
const HOLD_S := 0.6
## How long the other length of a take is offered.
const CHOICE_S := 4.0
const SETTINGS_PATH := "user://settings.cfg"
## For each song its arrangement and recording order; "session" holds the one restored at start.
const ARRANGEMENTS_PATH := "user://arrangements.cfg"
## The loops as the app was left: restored at the next start.
const SESSION := "Last session"
## The name sessions were saved under before 2026-12-20.
const LEGACY_SESSION := "Zuletzt"
const SETTINGS_VERSION := 1
const DEFAULTS := {
	"quantize": true,
	"repeats": true,
	"beats_per_bar": 4,
	"min_bpm": 80.0,
	"max_bpm": 160.0,
	"fallback": false,
	"bpm": 120.0,
	"monitor": false,
	"endless": false,
	"metronome": false,
}

@onready var guitar: Node = $Guitar
@onready var visual: ColorRect = $Visual
var _settings := {}
var _knobs := {}
var _dirty := false
var _save_in := 0.0
## Seconds until the loops are kept as the session, after a part or the song changed; below 0 nothing waits.
var _session_in := -1.0
var _info: Label
var _status: Label
var _dial: Control
var _tint := IDLE
var _note := ""
var _midi := -1
var _cents := 0.0
var _chord := ""
var _bpm := 0.0
var _pulse := 0.0
var _lamp: Panel
var _faders := {}
var _notches := {}
var _ducked := false
var _spectrum := PackedFloat32Array()
var _wave := PackedFloat32Array()
var _wave_peak := 0.05
var _rms := 0.0
var _out_rms := 0.0
var _alarm := 0.0
## Seconds the flower stays pink after the guard last struck or deepened a notch; resting notches stay quiet.
var _howl_left := 0.0
var _loop := {}
var _slot_names := PackedStringArray()
var _names_in := 0.0
var _part_buttons: Array[Button] = []
var _held_since := 0.0
var _rec: Button
var _song_button: Button
var _take := ""
var _blink := 0.0
var _msg: Label
var _choices: HBoxContainer
var _choices_left := 0.0
## Slots in the order they were recorded: the song when it was not arranged.
var _order: Array[int] = []
## [slot, times] pairs; empty: the recording order, once each.
var _song: Array = []
var _song_label: Label
var _part_menu: AcceptDialog
var _part_edit: LineEdit
var _part_slot := -1
var _song_menu: AcceptDialog
var _actions: HBoxContainer
var _retake_button: Button
var _delete_button: Button
var _confirm: ConfirmationDialog
var _confirmed := Callable()
var _songs_menu: AcceptDialog
var _songs_list: VBoxContainer
var _songs_edit: LineEdit
var _song_name := ""
## The arrangement of a song being loaded, applied once its loops are in.
var _restoring := {}
var _song_entries: HFlowContainer
var _song_add: HFlowContainer
var _settings_menu: AcceptDialog
var _setting_controls := {}
var _clipped := 0
var _clip_check := 0.0
var _voice_msg: Label
var _downloading := false
## The pedal scrolls once its content is taller than the screen (all parts, effects open).
var _pedal_scroll: ScrollContainer
var _pedal_body: VBoxContainer


func _ready() -> void:
	_fit_window()
	_spectrum.resize(BINS)
	_wave.resize(POINTS)
	_load_settings()
	_build_ui()
	guitar.started.connect(_on_started)
	guitar.failed.connect(func(msg: String) -> void:
		printerr("guitar_pal: ", msg)
		_info.text = "Error: " + msg)
	guitar.guard.connect(_on_guard)
	guitar.notch.connect(_on_notch)
	guitar.released.connect(_on_released)
	guitar.duck.connect(func(db: float) -> void:
		_ducked = db < 0.0
		_show_status())
	guitar.note.connect(_on_note)
	guitar.note_off.connect(_on_note_off)
	guitar.chord.connect(_on_chord)
	guitar.beat.connect(_on_beat)
	guitar.beat_off.connect(func() -> void:
		_bpm = 0.0
		_show_music())
	guitar.loop_event.connect(_on_loop_event)
	guitar.take_event.connect(_on_take_event)
	guitar.voice_event.connect(_on_voice_event)
	if OS.get_name() == "Android":
		get_tree().on_request_permissions_result.connect(_on_permission_result)
		if OS.request_permission(RECORD_AUDIO):
			guitar.start()
	else:
		guitar.start()


func _process(delta: float) -> void:
	if _downloading:
		var p: Dictionary = guitar.voice_progress()
		if p.total > 0:
			_voice_msg.text = "Loading the voice models: %d / %d MB" % [p.done >> 20, p.total >> 20]
	var a: PackedFloat32Array = guitar.analyze(BINS, POINTS)
	_rms = lerpf(_rms, a[0], 1.0 - exp(-delta * 6.0))
	_out_rms = lerpf(_out_rms, a[1 + BINS + POINTS], 1.0 - exp(-delta * 6.0))
	var rise := 1.0 - exp(-delta * 14.0)
	var fall := 1.0 - exp(-delta * 2.5)
	for i in BINS:
		var v := a[1 + i]
		_spectrum[i] = lerpf(_spectrum[i], v, rise if v > _spectrum[i] else fall)
	var peak := 0.0
	for i in POINTS:
		peak = maxf(peak, absf(a[1 + BINS + i]))
	_wave_peak = maxf(lerpf(_wave_peak, peak, fall), 0.05)
	var glide := 1.0 - exp(-delta * 8.0)
	for i in POINTS:
		_wave[i] = lerpf(_wave[i], a[1 + BINS + i] / _wave_peak, glide)
	_howl_left = maxf(0.0, _howl_left - delta)
	var howling := 1.0 if _ducked or _howl_left > 0.0 else 0.0
	_alarm = lerpf(_alarm, howling, 1.0 - exp(-delta * (8.0 if howling > _alarm else 1.5)))

	var mat := visual.material as ShaderMaterial
	mat.set_shader_parameter("rms", _rms)
	mat.set_shader_parameter("out_rms", _out_rms)
	mat.set_shader_parameter("spectrum", _spectrum)
	mat.set_shader_parameter("wave", _wave)
	mat.set_shader_parameter("alarm", _alarm)
	var on := Color(0.35, 1.0, 0.55) if guitar.is_running() else Color(0.2, 0.2, 0.2)
	(_lamp.get_theme_stylebox("panel") as StyleBoxFlat).bg_color = on.lerp(HOWL, _alarm)
	_pulse = lerpf(_pulse, 0.0, 1.0 - exp(-delta * 6.0))
	_loop = guitar.loop_state()
	_show_dial(mat, delta)
	_blink = fmod(_blink + delta * 2.0, 1.0)
	_names_in -= delta
	if _names_in <= 0.0:
		_names_in = 0.25
		_slot_names = guitar.slot_names()
	if _choices.visible:
		_choices_left -= delta
		_choices.visible = _choices_left > 0.0
	_clip_check -= delta
	if _clip_check <= 0.0:
		_clip_check = 1.0
		var clipped: int = guitar.input_clipped()
		if clipped > _clipped:
			_info.text = "The input clips: move the phone a bit away from the guitar."
		_clipped = clipped
	if _dirty:
		_save_in -= delta
		if _save_in <= 0.0:
			_save_settings()
	if _session_in >= 0.0:
		_session_in -= delta
		if _session_in < 0.0:
			if _take != "" or not _restoring.is_empty() or _loop.get("recording", -1) >= 0:
				_session_in = 1.0
			else:
				_save_session()
	_show_parts()
	_show_buttons()
	_fit_pedal()


func _on_permission_result(permission: String, granted: bool) -> void:
	if permission == RECORD_AUDIO:
		if granted:
			guitar.start()
		else:
			_info.text = "Guitar Pal needs the microphone."


# --- Settings ---------------------------------------------------------------------------------------------

func _load_settings() -> void:
	_settings = DEFAULTS.duplicate()
	var cfg := ConfigFile.new()
	if cfg.load(SETTINGS_PATH) != OK or cfg.get_value("app", "version", 0) != SETTINGS_VERSION:
		return
	for key in DEFAULTS:
		var v = cfg.get_value("app", key, DEFAULTS[key])
		if typeof(v) == typeof(DEFAULTS[key]) or (DEFAULTS[key] is float and v is int):
			_settings[key] = v
	for key in cfg.get_section_keys("knobs") if cfg.has_section("knobs") else []:
		_knobs[key] = float(cfg.get_value("knobs", key))


func _save_settings() -> void:
	_dirty = false
	var cfg := ConfigFile.new()
	cfg.set_value("app", "version", SETTINGS_VERSION)
	for key in _settings:
		cfg.set_value("app", key, _settings[key])
	for knob in _faders:
		cfg.set_value("knobs", knob, (_faders[knob] as Slider).value)
	cfg.save(SETTINGS_PATH)


func _changed() -> void:
	_dirty = true
	_save_in = 1.0


## Kept right away, not only when the app is left: it may be stopped without being told.
func _session_changed() -> void:
	_session_in = 1.0


func _put(key: String, value: Variant) -> void:
	_settings[key] = value
	_changed()
	_apply_settings()


## Hands the settings to the engine.
func _apply_settings() -> void:
	var take := {}
	for key in ["quantize", "repeats", "beats_per_bar", "min_bpm", "max_bpm", "fallback", "bpm"]:
		take[key] = _settings[key]
	guitar.take_settings(take)
	guitar.set_knob("monitor", 1.0 if _settings.monitor else 0.0)
	guitar.metronome(_settings.metronome)


func _restore_defaults() -> void:
	_settings = DEFAULTS.duplicate()
	for knob in _faders:
		var r: PackedFloat32Array = guitar.knob_range(knob)
		if r.size() == 3:
			(_faders[knob] as Slider).value = r[2]
	_show_settings()
	_apply_settings()
	_save_settings()


# --- Building the screen ----------------------------------------------------------------------------------

func _build_ui() -> void:
	var top := VBoxContainer.new()
	top.set_anchors_and_offsets_preset(Control.PRESET_TOP_WIDE, Control.PRESET_MODE_MINSIZE, 24)
	add_child(top)
	_dial = preload("res://dial.gd").new()
	_dial.set_anchors_and_offsets_preset(Control.PRESET_FULL_RECT)
	_dial.mouse_filter = Control.MOUSE_FILTER_IGNORE
	_dial.top = top
	add_child(_dial)
	move_child(_dial, top.get_index())
	_info = _label(top, "Starting …", 22)

	var pedal := PanelContainer.new()
	pedal.set_anchors_and_offsets_preset(Control.PRESET_BOTTOM_WIDE, Control.PRESET_MODE_MINSIZE, 28)
	pedal.grow_vertical = Control.GROW_DIRECTION_BEGIN
	pedal.add_theme_stylebox_override("panel", _box(Color(PEDAL, 0.92), 40, PEDAL.darkened(0.5), 6, 28))
	add_child(pedal)
	_dial.pedal = pedal
	_pedal_scroll = ScrollContainer.new()
	_pedal_scroll.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	pedal.add_child(_pedal_scroll)
	var body := VBoxContainer.new()
	body.add_theme_constant_override("separation", 18)
	body.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_pedal_scroll.add_child(body)
	_pedal_body = body

	var head := HBoxContainer.new()
	head.add_theme_constant_override("separation", 16)
	body.add_child(head)
	_lamp = Panel.new()
	_lamp.custom_minimum_size = Vector2(28, 28)
	_lamp.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_lamp.add_theme_stylebox_override("panel", _box(Color(0.2, 0.2, 0.2), 14, Color(0, 0, 0, 0.6), 3, 0))
	head.add_child(_lamp)
	var title := _label(head, "GUITAR PAL", 36)
	title.add_theme_color_override("font_color", CREAM)
	title.autowrap_mode = TextServer.AUTOWRAP_OFF
	title.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var gear := _big(head, "⚙", Color(0.15, 0.2, 0.2), func() -> void:
		_show_settings()
		_settings_menu.popup_centered(Vector2i(640, 1000)))
	gear.custom_minimum_size = Vector2(96, 80)
	gear.size_flags_horizontal = Control.SIZE_SHRINK_END
	gear.add_theme_font_size_override("font_size", 40)

	_build_looper(body)

	var effects := VBoxContainer.new()
	effects.add_theme_constant_override("separation", 18)
	effects.visible = false
	var fold := Button.new()
	fold.flat = true
	fold.alignment = HORIZONTAL_ALIGNMENT_LEFT
	fold.text = "EFFECTS  ▸"
	fold.add_theme_font_size_override("font_size", 22)
	for state in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
		fold.add_theme_color_override(state, GOLD)
	fold.pressed.connect(func() -> void:
		effects.visible = not effects.visible
		fold.text = "EFFECTS  ▾" if effects.visible else "EFFECTS  ▸")
	body.add_child(fold)
	body.add_child(effects)
	var hall := _group(effects, GROUPS[0])
	hall.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var lower := HBoxContainer.new()
	lower.add_theme_constant_override("separation", 20)
	effects.add_child(lower)
	for g in GROUPS.slice(1):
		_group(lower, g).size_flags_horizontal = Control.SIZE_EXPAND_FILL

	_status = _label(body, "", 22)
	_status.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	_build_part_menu()
	_build_song_menu()
	_build_settings_menu()
	_build_songs_menu()
	_build_confirm()


func _build_looper(parent: Node) -> void:
	var box := VBoxContainer.new()
	box.add_theme_constant_override("separation", 12)
	parent.add_child(box)

	_msg = _label(box, "Tap ● and just play.", 26)
	_msg.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	_msg.custom_minimum_size = Vector2(0, 72)

	_choices = HBoxContainer.new()
	_choices.add_theme_constant_override("separation", 12)
	_choices.visible = false
	box.add_child(_choices)

	var parts := GridContainer.new()
	parts.columns = 2
	parts.add_theme_constant_override("h_separation", 10)
	parts.add_theme_constant_override("v_separation", 10)
	box.add_child(parts)
	for i in SLOT_COLORS.size():
		var b := Button.new()
		b.custom_minimum_size = Vector2(0, 84)
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		b.add_theme_font_size_override("font_size", 26)
		b.visible = false
		b.button_down.connect(func() -> void: _held_since = Time.get_ticks_msec() / 1000.0)
		b.button_up.connect(func() -> void: _on_part_released(i))
		parts.add_child(b)
		_part_buttons.append(b)

	_actions = HBoxContainer.new()
	_actions.add_theme_constant_override("separation", 12)
	_actions.visible = false
	box.add_child(_actions)
	_retake_button = _big(_actions, "", PEDAL.darkened(0.35), func() -> void: _retake(_loop.get("playing", -1)))
	_delete_button = _big(_actions, "", PEDAL.darkened(0.35), func() -> void: _delete(_loop.get("playing", -1)))
	for b in [_retake_button, _delete_button]:
		b.custom_minimum_size = Vector2(0, 76)
		b.add_theme_font_size_override("font_size", 24)

	var main := HBoxContainer.new()
	main.add_theme_constant_override("separation", 12)
	box.add_child(main)
	_rec = _big(main, "● Record", ALARM.darkened(0.2), func() -> void: guitar.take())
	_rec.size_flags_stretch_ratio = 1.6
	_song_button = _big(main, "▶ Song", PEDAL.lightened(0.25), func() -> void:
		if _loop.get("playing", -1) >= 0:
			guitar.loop_command("stop", "")
		else:
			_play_song())

	var song_row := HBoxContainer.new()
	song_row.add_theme_constant_override("separation", 12)
	box.add_child(song_row)
	_song_label = _label(song_row, "", 20)
	_song_label.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var songs := Button.new()
	songs.text = "Songs"
	songs.add_theme_font_size_override("font_size", 20)
	songs.pressed.connect(_show_songs_menu)
	song_row.add_child(songs)
	var edit := Button.new()
	edit.text = "Order ✎"
	edit.add_theme_font_size_override("font_size", 20)
	edit.pressed.connect(func() -> void:
		_show_song_menu()
		_song_menu.popup_centered(Vector2i(640, 700)))
	song_row.add_child(edit)
	_show_song()


## As tall as its content, but never taller than the screen: the rest scrolls.
func _fit_pedal() -> void:
	var room := get_viewport_rect().size.y - 2 * 28 - 28 - 40
	var want := minf(_pedal_body.get_combined_minimum_size().y, room)
	if not is_equal_approx(_pedal_scroll.custom_minimum_size.y, want):
		_pedal_scroll.custom_minimum_size.y = want


## A big, plainly coloured button.
func _big(parent: Node, text: String, color: Color, on_press: Callable) -> Button:
	var b := Button.new()
	b.text = text
	b.custom_minimum_size = Vector2(0, 110)
	b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	b.add_theme_font_size_override("font_size", 30)
	_paint(b, color)
	b.pressed.connect(on_press)
	parent.add_child(b)
	return b


func _paint(b: Button, color: Color, border := Color(0, 0, 0, 0.5)) -> void:
	var style := _box(color, 18, border, 3, 10)
	for state in ["normal", "hover", "pressed", "focus"]:
		b.add_theme_stylebox_override(state, style)
	b.add_theme_stylebox_override("disabled", _box(color.darkened(0.6), 18, border, 3, 10))
	for state in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
		b.add_theme_color_override(state, CREAM)
	b.add_theme_color_override("font_disabled_color", Color(CREAM, 0.35))


func _build_part_menu() -> void:
	_part_menu = AcceptDialog.new()
	_part_menu.title = "Part"
	_part_menu.ok_button_text = "Close"
	var box := VBoxContainer.new()
	box.add_theme_constant_override("separation", 12)
	_part_menu.add_child(box)
	var names := GridContainer.new()
	names.columns = 3
	box.add_child(names)
	for n in guitar.part_names():
		var b := Button.new()
		b.text = n
		b.custom_minimum_size = Vector2(180, 80)
		b.add_theme_font_size_override("font_size", 26)
		b.pressed.connect(func() -> void: _name_part(n))
		names.add_child(b)
	var own := HBoxContainer.new()
	box.add_child(own)
	_part_edit = LineEdit.new()
	_part_edit.placeholder_text = "Own name"
	_part_edit.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_part_edit.add_theme_font_size_override("font_size", 24)
	_part_edit.text_submitted.connect(func(t: String) -> void: _name_part(t))
	own.add_child(_part_edit)
	var ok := Button.new()
	ok.text = "OK"
	ok.add_theme_font_size_override("font_size", 24)
	ok.pressed.connect(func() -> void: _name_part(_part_edit.text))
	own.add_child(ok)
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 12)
	box.add_child(row)
	for action in [["↻ Record again", _retake], ["✕ Delete", _delete]]:
		var b := Button.new()
		b.text = action[0]
		b.custom_minimum_size = Vector2(0, 80)
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		b.add_theme_font_size_override("font_size", 24)
		var run: Callable = action[1]
		b.pressed.connect(func() -> void: run.call(_part_slot))
		row.add_child(b)
	_big_ok(_part_menu)
	add_child(_part_menu)


func _name_part(name: String) -> void:
	if _part_slot >= 0 and name.strip_edges() != "":
		guitar.name_part(_part_slot, name.strip_edges())
		_names_in = 0.1
	_part_menu.hide()


func _build_song_menu() -> void:
	_song_menu = AcceptDialog.new()
	_song_menu.title = "Song order"
	_song_menu.ok_button_text = "Done"
	var box := VBoxContainer.new()
	box.add_theme_constant_override("separation", 14)
	_song_menu.add_child(box)
	_label(box, "Tap: more often (×1 … ×4).  Hold: remove.", 20)
	_song_entries = HFlowContainer.new()
	box.add_child(_song_entries)
	_label(box, "Add:", 20)
	_song_add = HFlowContainer.new()
	box.add_child(_song_add)
	var reset := Button.new()
	reset.text = "As recorded"
	reset.add_theme_font_size_override("font_size", 22)
	reset.pressed.connect(func() -> void:
		_song.clear()
		_show_song_menu())
	box.add_child(reset)
	var endless := CheckButton.new()
	endless.text = "Endless (intro only the first time)"
	endless.add_theme_font_size_override("font_size", 22)
	endless.toggled.connect(func(on: bool) -> void: _put("endless", on))
	box.add_child(endless)
	_setting_controls["endless_song"] = endless
	_song_menu.confirmed.connect(_show_song)
	_big_ok(_song_menu)
	add_child(_song_menu)


func _show_song_menu() -> void:
	_session_changed()
	(_setting_controls["endless_song"] as CheckButton).set_pressed_no_signal(_settings.endless)
	for c in _song_entries.get_children():
		c.queue_free()
	for c in _song_add.get_children():
		c.queue_free()
	var arranged := _arrangement()
	for k in arranged.size():
		var entry: Array = arranged[k]
		var b := Button.new()
		b.text = "%s ×%d" % [_name(entry[0]), entry[1]]
		b.custom_minimum_size = Vector2(0, 70)
		b.add_theme_font_size_override("font_size", 22)
		_paint(b, SLOT_COLORS[entry[0]].darkened(0.4))
		b.button_down.connect(func() -> void: _held_since = Time.get_ticks_msec() / 1000.0)
		b.button_up.connect(func() -> void:
			_song = _arrangement()
			if Time.get_ticks_msec() / 1000.0 - _held_since >= HOLD_S:
				_song.remove_at(k)
			else:
				_song[k] = [entry[0], entry[1] % 4 + 1]
			_show_song_menu())
		_song_entries.add_child(b)
	for s in _order:
		var b := Button.new()
		b.text = "+ " + _name(s)
		b.custom_minimum_size = Vector2(0, 70)
		b.add_theme_font_size_override("font_size", 22)
		b.pressed.connect(func() -> void:
			_song = _arrangement()
			_song.append([s, 1])
			_show_song_menu())
		_song_add.add_child(b)
	_show_song()


func _build_settings_menu() -> void:
	_settings_menu = AcceptDialog.new()
	_settings_menu.title = "Settings"
	_settings_menu.ok_button_text = "Done"
	var scroll := ScrollContainer.new()
	scroll.custom_minimum_size = Vector2(600, 900)
	_settings_menu.add_child(scroll)
	var box := VBoxContainer.new()
	box.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	box.add_theme_constant_override("separation", 14)
	scroll.add_child(box)
	_check(box, "quantize", "Round to whole bars (auto-quantize)")
	_check(box, "repeats", "Detect repeats")
	_check(box, "endless", "Endless song (intro only the first time)")
	_check(box, "metronome", "Click (metronome)")
	_check(box, "monitor", "Hear the guitar through the speaker (may howl)")

	var meter_row := HBoxContainer.new()
	box.add_child(meter_row)
	_row_label(meter_row, "Time signature").size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var meter := OptionButton.new()
	meter.add_theme_font_size_override("font_size", 22)
	for m in METERS:
		meter.add_item("%d/4" % m)
	meter.item_selected.connect(func(i: int) -> void: _put("beats_per_bar", METERS[i]))
	meter_row.add_child(meter)
	_setting_controls["beats_per_bar"] = meter

	var range_row := HBoxContainer.new()
	box.add_child(range_row)
	_row_label(range_row, "Tempo from").size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_spin(range_row, "min_bpm", 40, 200)
	_row_label(range_row, "to")
	_spin(range_row, "max_bpm", 60, 300)

	_check(box, "fallback", "Fallback: count-in, then whole bars")
	var bpm_row := HBoxContainer.new()
	box.add_child(bpm_row)
	_row_label(bpm_row, "Fallback tempo").size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_spin(bpm_row, "bpm", 40, 240)

	if guitar.has_voice():
		_build_voice(box)

	var clear := Button.new()
	clear.text = "Delete all parts"
	clear.custom_minimum_size = Vector2(0, 72)
	clear.add_theme_font_size_override("font_size", 22)
	clear.pressed.connect(func() -> void:
		_settings_menu.hide()
		_ask("Delete all parts?", "Delete all", func() -> void:
			guitar.loop_command("reset", "")
			_order.clear()
			_song.clear()
			_song_name = ""
			_session_changed()
			_show_song()))
	box.add_child(clear)
	var reset := Button.new()
	reset.text = "Restore defaults"
	reset.custom_minimum_size = Vector2(0, 80)
	reset.add_theme_font_size_override("font_size", 24)
	reset.pressed.connect(_restore_defaults)
	box.add_child(reset)
	_big_ok(_settings_menu)
	add_child(_settings_menu)


func _big_ok(dialog: AcceptDialog) -> void:
	var theme := Theme.new()
	theme.default_font_size = 24
	dialog.theme = theme
	dialog.add_theme_constant_override("buttons_min_width", 240)
	dialog.add_theme_constant_override("buttons_min_height", 72)
	var ok := dialog.get_ok_button()
	ok.custom_minimum_size = Vector2(240, 72)
	ok.add_theme_font_size_override("font_size", 24)


func _check(parent: Node, key: String, text: String) -> void:
	var c := CheckButton.new()
	c.text = text
	c.add_theme_font_size_override("font_size", 22)
	c.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	c.toggled.connect(func(on: bool) -> void: _put(key, on))
	parent.add_child(c)
	_setting_controls[key] = c


func _row_label(parent: Node, text: String) -> Label:
	var l := _label(parent, text, 22)
	l.autowrap_mode = TextServer.AUTOWRAP_OFF
	return l


func _spin(parent: Node, key: String, lo: float, hi: float) -> void:
	var s := SpinBox.new()
	s.min_value = lo
	s.max_value = hi
	s.suffix = "BPM"
	s.custom_minimum_size = Vector2(170, 0)
	s.get_line_edit().add_theme_font_size_override("font_size", 22)
	s.value_changed.connect(func(v: float) -> void: _put(key, v))
	parent.add_child(s)
	_setting_controls[key] = s


## The controls under ⚙ show the settings, without sending them again.
func _show_settings() -> void:
	for key in _setting_controls:
		var c: Control = _setting_controls[key]
		var v = _settings.get("endless" if key == "endless_song" else key)
		if c is CheckButton:
			(c as CheckButton).set_pressed_no_signal(v)
		elif c is SpinBox:
			(c as SpinBox).set_value_no_signal(v)
		elif c is OptionButton:
			(c as OptionButton).select(maxi(METERS.find(v), 0))


## Asks `question`; on `yes_text` runs `on_yes`. Close other dialogs first: only one is shown at a time.
func _ask(question: String, yes_text: String, on_yes: Callable) -> void:
	_confirm.dialog_text = question
	_confirm.ok_button_text = yes_text
	_confirmed = on_yes
	_confirm.popup_centered(Vector2i(600, 260))


func _build_confirm() -> void:
	_confirm = ConfirmationDialog.new()
	_confirm.title = "Sure?"
	_confirm.cancel_button_text = "No"
	_confirm.get_label().add_theme_font_size_override("font_size", 28)
	_confirm.get_label().horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	_big_ok(_confirm)
	_confirm.confirmed.connect(func() -> void: _confirmed.call())
	add_child(_confirm)


func _retake(slot: int) -> void:
	if _bars(slot) == 0:
		return
	_part_menu.hide()
	_ask("Record %s again?\nThe old one stays until the new one is done." % _name(slot), "Record again",
		func() -> void: guitar.retake(slot))


func _delete(slot: int) -> void:
	if _bars(slot) == 0:
		return
	_part_menu.hide()
	var name := _name(slot)
	_ask("Delete %s?" % name, "Delete", func() -> void: guitar.loop_command("clear", name))


# --- Songs on disk ----------------------------------------------------------------------------------------

func _build_songs_menu() -> void:
	_songs_menu = AcceptDialog.new()
	_songs_menu.title = "Songs"
	_songs_menu.ok_button_text = "Close"
	var box := VBoxContainer.new()
	box.add_theme_constant_override("separation", 14)
	_songs_menu.add_child(box)
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 12)
	box.add_child(row)
	_songs_edit = LineEdit.new()
	_songs_edit.placeholder_text = "Song name"
	_songs_edit.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_songs_edit.add_theme_font_size_override("font_size", 24)
	_songs_edit.text_submitted.connect(func(t: String) -> void: _save_as(t))
	row.add_child(_songs_edit)
	var save := Button.new()
	save.text = "Save"
	save.custom_minimum_size = Vector2(0, 72)
	save.add_theme_font_size_override("font_size", 24)
	save.pressed.connect(func() -> void: _save_as(_songs_edit.text))
	row.add_child(save)
	_label(box, "Open:", 22)
	var scroll := ScrollContainer.new()
	scroll.custom_minimum_size = Vector2(0, 520)
	box.add_child(scroll)
	_songs_list = VBoxContainer.new()
	_songs_list.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_songs_list.add_theme_constant_override("separation", 10)
	scroll.add_child(_songs_list)
	_big_ok(_songs_menu)
	add_child(_songs_menu)


func _show_songs_menu() -> void:
	_songs_edit.text = _song_name
	for c in _songs_list.get_children():
		c.queue_free()
	var names: PackedStringArray = guitar.songs(_songs_dir())
	for name in names:
		var b := Button.new()
		b.text = name
		b.custom_minimum_size = Vector2(0, 76)
		b.add_theme_font_size_override("font_size", 24)
		b.pressed.connect(func() -> void: _open(name))
		_songs_list.add_child(b)
	if names.is_empty():
		_label(_songs_list, "No songs saved yet.", 22)
	_songs_menu.popup_centered(Vector2i(640, 820))


func _songs_dir() -> String:
	return OS.get_user_data_dir().path_join("songs")


func _session_dir() -> String:
	return OS.get_user_data_dir().path_join("session")


func _save_as(name: String) -> void:
	name = name.strip_edges()
	if name == "":
		return
	_songs_menu.hide()
	if name != _song_name and name in guitar.songs(_songs_dir()):
		_ask("\"%s\" already exists. Replace it?" % name, "Replace", func() -> void: _save_song(name))
	else:
		_save_song(name)


func _save_song(name: String) -> void:
	var error: String = guitar.save_song(_songs_dir(), name)
	if error != "":
		_msg.text = "Not saved: " + error
		return
	_song_name = name
	_store_arrangement("songs", name)
	_msg.text = "Saved: \"%s\"" % name


func _open(name: String) -> void:
	_songs_menu.hide()
	if _order.is_empty():
		_load_song("songs", name)
	else:
		_ask("Open \"%s\"?\nThe parts in the looper are replaced." % name, "Open", func() -> void:
			_load_song("songs", name))


## `section` "songs": a saved song; "session": the loops as the app was left.
func _load_song(section: String, name: String, quiet := false) -> bool:
	var dir := _songs_dir() if section == "songs" else _session_dir()
	_restoring = _arrangements().get_value(section, name, {})
	var error: String = guitar.load_song(dir, name)
	if error != "":
		_restoring = {}
		if not quiet:
			_msg.text = "Not opened: " + error
		return false
	_order.clear()
	_song.clear()
	_song_name = name if section == "songs" else _restoring.get("name", "")
	_slot_names = guitar.slot_names()
	_show_song()
	return true


## Once the loops of a loaded song are in: its recording order and arrangement.
func _restore_arrangement() -> void:
	if _restoring.is_empty():
		return
	var order: Array = _restoring.get("order", [])
	for slot in order:
		if not slot in _order:
			return
	_order.assign(order)
	_song = _restoring.get("song", [])
	_restoring = {}


func _arrangements() -> ConfigFile:
	var cfg := ConfigFile.new()
	cfg.load(ARRANGEMENTS_PATH)
	return cfg


func _store_arrangement(section: String, name: String) -> void:
	var cfg := _arrangements()
	cfg.set_value(section, name, {"order": _order, "song": _song, "name": _song_name})
	cfg.save(ARRANGEMENTS_PATH)


## Leaving the app keeps the loops: they come back at the next start.
func _notification(what: int) -> void:
	if what in [NOTIFICATION_APPLICATION_PAUSED, NOTIFICATION_WM_CLOSE_REQUEST, NOTIFICATION_WM_GO_BACK_REQUEST]:
		_save_session()


## The loops as the app was left; a missing or broken session just starts empty.
func _restore_session() -> void:
	for name in [SESSION, LEGACY_SESSION]:
		if _load_song("session", name, true):
			return
	var cfg := _arrangements()
	cfg.set_value("session", "kept", false)
	cfg.save(ARRANGEMENTS_PATH)


func _save_session() -> void:
	if _dirty:
		_save_settings()
	if guitar == null or not guitar.is_running() or _take != "":
		return
	var cfg := _arrangements()
	var kept: bool = not _order.is_empty() and guitar.save_song(_session_dir(), SESSION) == ""
	cfg.set_value("session", "kept", kept)
	cfg.save(ARRANGEMENTS_PATH)
	if kept:
		_store_arrangement("session", SESSION)


# --- The looper on screen ---------------------------------------------------------------------------------

func _name(slot: int) -> String:
	return _slot_names[slot] if slot >= 0 and slot < _slot_names.size() else ""


func _bars(slot: int) -> int:
	var bars: PackedInt32Array = _loop.get("slot_bars", PackedInt32Array())
	return bars[slot] if slot >= 0 and slot < bars.size() else 0


## The song as [slot, times]: as arranged, else the recording order once each; only parts that hold a loop.
func _arrangement() -> Array:
	var out := []
	if _song.is_empty():
		for s in _order:
			out.append([s, 1])
	else:
		for e in _song:
			if e[0] in _order:
				out.append(e)
	return out


func _show_song() -> void:
	var parts: PackedStringArray = []
	for e in _arrangement():
		parts.append(_name(e[0]) + ("" if e[1] == 1 else " ×%d" % e[1]))
	_song_label.text = ("Song: " + " → ".join(parts)) if not parts.is_empty() else "Song: no parts yet"


func _play_song() -> void:
	var flat := PackedInt32Array()
	for e in _arrangement():
		flat.append(e[0])
		flat.append(e[1])
	if flat.is_empty():
		_msg.text = "Record a part first: tap ●."
		return
	guitar.song(flat, _settings.endless)


func _on_part_released(i: int) -> void:
	if Time.get_ticks_msec() / 1000.0 - _held_since >= HOLD_S:
		_part_slot = i
		_part_edit.text = ""
		_part_menu.title = _name(i)
		_part_menu.popup_centered(Vector2i(600, 420))
	elif _loop.get("playing", -1) != i:
		guitar.loop_command("play", _name(i))


## A part's button: shown once it holds a loop; bright while it plays, blinking while it comes next.
func _show_parts() -> void:
	for i in _part_buttons.size():
		var b := _part_buttons[i]
		var n := _bars(i)
		b.visible = n > 0
		if n == 0:
			continue
		var c: Color = SLOT_COLORS[i]
		var playing: bool = _loop.get("playing", -1) == i
		var bg := c.darkened(0.45)
		if playing:
			bg = c.lightened(0.05)
			b.text = "%s   %d / %d" % [_name(i), _loop.get("bar", 0) + 1, n]
		else:
			b.text = "%s   %d bars" % [_name(i), n]
		if _loop.get("queued", -1) == i and _blink < 0.5:
			bg = c.lightened(0.3)
		_paint(b, bg, c)
		var font := Color(0.05, 0.05, 0.05) if playing else CREAM
		for state in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
			b.add_theme_color_override(state, font)


func _show_buttons() -> void:
	var recording: bool = _loop.get("recording", -1) >= 0 or _loop.get("counting_in", false)
	match _take:
		"listening":
			_rec.text = "■ Done"
			_paint(_rec, ALARM if _blink < 0.5 else ALARM.darkened(0.4))
		"cutting":
			_rec.text = "… cutting"
			_paint(_rec, ALARM.darkened(0.5))
		_:
			_rec.text = "■ Done" if recording else "● Record"
			_paint(_rec, ALARM if recording and _blink < 0.5 else ALARM.darkened(0.2))
	var playing: bool = _loop.get("playing", -1) >= 0
	_actions.visible = playing and _take == ""
	if _actions.visible:
		var name := _name(_loop.get("playing", -1))
		_retake_button.text = "↻ %s again" % name
		_delete_button.text = "✕ Delete %s" % name
	_song_button.disabled = not playing and _arrangement().is_empty()
	_song_button.text = "■ Stop" if playing else "▶ Song"
	_paint(_song_button, Color(0.2, 0.22, 0.22) if playing else PEDAL.lightened(0.25))


func _on_take_event(kind: String, slot: int, bars: int, bpm: float, passes: int, choices: PackedInt32Array,
		why: String) -> void:
	if kind == "hearing":
		_take = "listening"
	else:
		_take = kind if kind in ["listening", "cutting"] else ""
	match kind:
		"listening":
			_choices.visible = false
			_msg.text = "Listening: just play.\nTap ■ Done whenever you like."
		"hearing":
			var again := ", played %d×" % passes if passes > 1 else ""
			_msg.text = "Hearing … %d bars%s, %d BPM" % [bars, again, roundi(bpm)]
		"cutting":
			_msg.text = "Cutting the loop …"
		"took":
			if not slot in _order:
				_order.append(slot)
			_names_in = 0.0
			_slot_names = guitar.slot_names()
			var again := ", played %d×" % passes if passes > 1 else ""
			_msg.text = "%s: %d bars, %d BPM%s" % [_name(slot), bars, roundi(bpm), again]
			_show_choices(choices, bars)
			_show_song()
		"missed":
			var reasons := {
				"silence": "Heard nothing. Tap ● and play again.",
				"full": "All 8 parts are full: hold a part and delete it.",
				"busy": "Busy right now: please tap again.",
				"reset": "The parts were replaced meanwhile: tap ● again.",
			}
			_msg.text = reasons.get(why, why)


## Between two bar counts: both as big buttons, the one taken first marked; gone after a few seconds.
func _show_choices(choices: PackedInt32Array, taken: int) -> void:
	for c in _choices.get_children():
		c.queue_free()
	_choices.visible = choices.size() > 1
	_choices_left = CHOICE_S
	if choices.size() < 2:
		return
	for bars in choices:
		var word := "Pad to" if bars > choices[0] or (bars == choices[0] and bars > choices[1]) else "Cut to"
		var b := _big(_choices, "%s%s %d bars" % ["✓ " if bars == taken else "", word, bars],
			GOLD.darkened(0.3 if bars == taken else 0.6), func() -> void:
				guitar.take_length(bars)
				_show_choices(choices, bars))
		b.custom_minimum_size = Vector2(0, 84)
		b.add_theme_font_size_override("font_size", 24)


func _on_loop_event(kind: String, slot: int, bars: int, why: String) -> void:
	match kind:
		"count_in":
			_msg.text = "Counting in …"
		"recording":
			_msg.text = "Recording %s: tap ■ Done at the end" % _name(slot)
		"recorded":
			if not slot in _order:
				_order.append(slot)
			_session_changed()
			_msg.text = "%s: %d bars" % [_name(slot), bars]
			_show_song()
		"loaded":
			if not slot in _order:
				_order.append(slot)
			_restore_arrangement()
			_msg.text = "Opened: %s. ▶ plays the song." % _song_name if _song_name != "" else "Carry on where you left off."
			_show_song()
		"queued":
			_msg.text = "%s comes at the loop end" % _name(slot)
		"stopped":
			if _take == "":
				_msg.text = "Stopped. ● for a new part, ▶ for the song."
		"cleared":
			_order.erase(slot)
			_session_changed()
			var kept := []
			for e in _song:
				if e[0] != slot:
					kept.append(e)
			_song = kept
			_msg.text = "%s deleted" % _name(slot)
			_show_song()
		"refused":
			var reasons := {
				"empty": "%s is empty" % _name(slot),
				"busy": "%s is playing: ■ Stop first" % _name(slot) if slot >= 0 else "Busy right now",
				"tempo": "The tempo is fixed while there are parts",
				"slot": "There is no such part",
			}
			_msg.text = reasons.get(why, why)


## On the desktop: as tall as the screen allows, in the phone's 9:16.
func _fit_window() -> void:
	if OS.has_feature("mobile"):
		return
	var free := DisplayServer.screen_get_usable_rect(DisplayServer.window_get_current_screen())
	var h := int(free.size.y * 0.9)
	var size := Vector2i(int(h * 9.0 / 16.0), h)
	var window := get_window()
	window.size = size
	window.position = free.position + (free.size - size) / 2


func _build_voice(parent: Node) -> void:
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 8)
	parent.add_child(row)
	var voice := CheckButton.new()
	voice.text = "Voice"
	voice.tooltip_text = "Record and play parts by voice (700 MB download the first time)."
	voice.toggled.connect(func(on: bool) -> void:
		if on:
			_voice_msg.text = "Starting voice …"
			guitar.start_voice(OS.get_user_data_dir().path_join("models"))
		else:
			_downloading = false
			_voice_msg.text = ""
			guitar.stop_voice())
	row.add_child(voice)
	var wake := CheckButton.new()
	wake.text = "Only after \"Pal\""
	wake.toggled.connect(func(on: bool) -> void: guitar.voice_wake(on))
	row.add_child(wake)
	_voice_msg = _label(parent, "", 18)


func _on_voice_event(kind: String, text: String, understood: bool) -> void:
	_downloading = kind == "downloading"
	if _voice_msg == null:
		return
	match kind:
		"downloading":
			_voice_msg.text = "Loading the voice models …"
		"ready":
			_voice_msg.text = "Listening"
		"heard":
			_voice_msg.text = ("Heard: %s" if understood else "Heard, no command: %s") % text
		"failed":
			_voice_msg.text = "Voice: " + text
			printerr("guitar_pal: voice: ", text)


func _group(parent: Node, group: Array) -> Control:
	var box := VBoxContainer.new()
	parent.add_child(box)
	var caption := _label(box, group[0], 22)
	caption.add_theme_color_override("font_color", GOLD)
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 4)
	box.add_child(row)
	for f in group[1]:
		row.add_child(_fader(f[0], f[1], f[2]))
	return box


func _fader(knob: String, text: String, unit: String) -> Control:
	var r: PackedFloat32Array = guitar.knob_range(knob)
	var col := VBoxContainer.new()
	col.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	col.add_theme_constant_override("separation", 6)
	var shown := _label(col, "", 22)
	shown.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	var slider := VSlider.new()
	slider.min_value = r[0]
	slider.max_value = r[1]
	slider.step = (r[1] - r[0]) / 200.0
	slider.value = _knobs.get(knob, r[2])
	slider.custom_minimum_size = Vector2(80, 230)
	slider.size_flags_horizontal = Control.SIZE_SHRINK_CENTER
	slider.add_theme_stylebox_override("slider", _box(Color(0.04, 0.05, 0.05), 6, Color(0, 0, 0, 0), 0, 0, 5))
	var fill := _box(GOLD, 6, Color(0, 0, 0, 0), 0, 0, 5)
	slider.add_theme_stylebox_override("grabber_area", fill)
	slider.add_theme_stylebox_override("grabber_area_highlight", fill)
	var cap := _cap()
	slider.add_theme_icon_override("grabber", cap)
	slider.add_theme_icon_override("grabber_highlight", cap)
	col.add_child(slider)
	var caption := _label(col, text, 20)
	caption.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	var show := func(v: float) -> void: shown.text = _fmt(v, unit, r)
	show.call(slider.value)
	slider.value_changed.connect(func(v: float) -> void:
		show.call(v)
		guitar.set_knob(knob, v)
		_changed())
	_faders[knob] = slider
	return col


func _fmt(v: float, unit: String, r: PackedFloat32Array) -> String:
	match unit:
		"ms":
			return "%d" % roundi(v)
		"s":
			return "%.1f" % v
		"dB":
			return "%+d" % roundi(v)
	return "%.1f" % (10.0 * (v - r[0]) / (r[1] - r[0]))


## A fader cap: a light block with a dark line across.
func _cap() -> Texture2D:
	var img := Image.create(64, 32, false, Image.FORMAT_RGBA8)
	img.fill(Color(0.88, 0.88, 0.84))
	img.fill_rect(Rect2i(0, 0, 64, 3), Color(1, 1, 1))
	img.fill_rect(Rect2i(0, 29, 64, 3), Color(0.45, 0.45, 0.42))
	img.fill_rect(Rect2i(5, 14, 54, 4), Color(0.1, 0.1, 0.1))
	return ImageTexture.create_from_image(img)


func _box(bg: Color, radius: int, border: Color, border_w: int, pad: int, thickness := 0) -> StyleBoxFlat:
	var b := StyleBoxFlat.new()
	b.bg_color = bg
	b.set_corner_radius_all(radius)
	b.border_color = border
	b.set_border_width_all(border_w)
	b.set_content_margin_all(pad)
	if thickness > 0:
		b.content_margin_left = thickness
		b.content_margin_right = thickness
	return b


func _label(parent: Node, text: String, size: int) -> Label:
	var l := Label.new()
	l.text = text
	l.add_theme_font_size_override("font_size", size)
	l.add_theme_color_override("font_shadow_color", Color(0, 0, 0, 0.7))
	l.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	parent.add_child(l)
	return l


func _on_started(mic: String, sample_rate: int, bluetooth: bool) -> void:
	_info.text = "Microphone: %s, %d Hz" % [mic, sample_rate]
	print("guitar_pal: started, ", _info.text)
	if bluetooth:
		_info.text += "\nBluetooth is too late to play along: use a cable or the speaker."
	for knob in _faders:
		guitar.set_knob(knob, _faders[knob].value)
	_apply_settings()
	_slot_names = guitar.slot_names()
	_order.clear()
	_song.clear()
	_show_song()
	if _arrangements().get_value("session", "kept", false):
		_restore_session()


func _on_guard(on: bool) -> void:
	_notches.clear()
	_ducked = false
	_status.text = "Speaker: howl guard on" if on else "Headphones"


func _on_notch(freq: float, depth_db: float) -> void:
	_notches[int(freq)] = depth_db
	_howl_left = 1.5
	_show_status()


func _on_released(freq: float) -> void:
	_notches.erase(int(freq))
	_show_status()


func _show_status() -> void:
	if _ducked:
		_status.text = "Howling! Turned down: move the phone away from the guitar."
	elif _notches.is_empty():
		_status.text = "Speaker: howl guard on"
	else:
		var parts: PackedStringArray = []
		for f in _notches:
			parts.append("%.1f kHz" % (f / 1000.0) if f >= 1000 else "%d Hz" % f)
		_status.text = "Howl damped: " + ", ".join(parts)


func _on_note(note_name: String, midi: int, cents: float) -> void:
	_note = note_name
	_midi = midi
	_cents = cents
	_show_music()


func _on_note_off(_off: int) -> void:
	_note = ""
	_show_music()


func _on_chord(chord_name: String) -> void:
	_chord = chord_name
	_show_music()


func _on_beat(bpm: float) -> void:
	_bpm = bpm
	_pulse = 1.0
	_show_music()


## The flower takes the colour of the part playing (red while recording, its rim pulsing on the beat).
func _show_dial(mat: ShaderMaterial, delta: float) -> void:
	var recording: bool = _loop.get("recording", -1) >= 0 or _loop.get("counting_in", false) \
		or _take == "listening"
	var playing: int = _loop.get("playing", -1)
	var want := IDLE
	if recording:
		want = RECORDING
	elif playing >= 0 and playing < SLOT_COLORS.size():
		want = SLOT_COLORS[playing].darkened(0.2)
	_tint = _tint.lerp(want, 1.0 - exp(-delta * 3.0))
	mat.set_shader_parameter("tint", _tint)
	var beat := _pulse
	if _loop.get("running", false):
		beat = pow(1.0 - float(_loop.get("beat_phase", 0.0)), 3.0)
	mat.set_shader_parameter("rim_glow", 1.0 + (2.5 * beat if recording else 0.0))

	var song := []
	for e in _arrangement():
		song.append([_name(e[0]) + ("" if e[1] == 1 else " ×%d" % e[1]), SLOT_COLORS[e[0] % SLOT_COLORS.size()]])
	_dial.song = song
	_dial.song_at = _loop.get("song_part", -1)
	_dial.loop = _loop
	_dial.tint = _tint
	_dial.queue_redraw()


func _show_music() -> void:
	_dial.note_text = _note
	_dial.note_pc = _midi % 12 if _note != "" else -1
	_dial.cents = _cents
	if _dial.chord != _chord:
		_dial.set_chord(_chord)
	_dial.bpm = _bpm
