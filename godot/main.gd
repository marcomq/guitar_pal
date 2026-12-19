extends Control
## A flower that moves with the sound (flower.gdshader) above an effect pedal with one fader per knob of
## GuitarNode, in groups. Ranges and defaults come from the knobs (fx::params::KNOBS). At the top, what is
## played: the note and how far off it is, the chord, the tempo, lit up on each beat. In the pedal, the looper:
## one button per named loop (tap: record when empty, end the take, play; hold: rename or clear) and a
## timeline of what played, with the bar, the beats and a countdown to the next loop.

const RECORD_AUDIO := "android.permission.RECORD_AUDIO"
const BINS := 64
const POINTS := 128
const PEDAL := Color(0.08, 0.42, 0.36)
const ALARM := Color(0.85, 0.15, 0.1)
## Groups of [knob, label, unit]; unit "" shows 0..10.
const GROUPS := [
	["REVERB", [
		["reverb_mix", "Mix", ""],
		["room", "Room", ""],
		["decay_s", "Decay", "s"],
		["tone", "Tone", ""],
		["wood", "Wood", ""],
	]],
	["ECHO", [
		["echo_mix", "Mix", ""],
		["echo_ms", "Time", "ms"],
		["echo_feedback", "Repeats", ""],
	]],
	["", [
		["guard_strength", "Guard", ""],
		["output_gain_db", "Volume", "dB"],
		["loop_offset_ms", "Sync", "ms"],
	]],
]
## One colour per looper slot.
const SLOT_COLORS := [
	Color(0.55, 0.75, 0.95), Color(0.4, 0.8, 0.45), Color(0.95, 0.75, 0.3), Color(0.8, 0.5, 0.9),
	Color(0.95, 0.45, 0.35), Color(0.4, 0.85, 0.85), Color(0.85, 0.85, 0.5), Color(0.75, 0.6, 0.5),
]
const METERS := [2, 3, 4, 5, 6, 7]
const HOLD_S := 0.6
const HISTORY := 8

@onready var guitar: Node = $Guitar
@onready var visual: ColorRect = $Visual
var _info: Label
var _status: Label
var _music: Label
var _note := ""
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
var _alarm := 0.0
var _loop := {}
var _slot_names := PackedStringArray()
var _slot_buttons: Array[Button] = []
var _held_since := 0.0
var _history: Array[int] = []
var _taps: Array[float] = []
var _bpm_box: SpinBox
var _meter: OptionButton
var _timeline: Control
var _loop_msg: Label
var _rename: AcceptDialog
var _rename_edit: LineEdit
var _rename_slot := -1
var _blink := 0.0
var _voice_msg: Label
var _downloading := false


func _ready() -> void:
	_fit_window()
	_spectrum.resize(BINS)
	_wave.resize(POINTS)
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
	guitar.voice_event.connect(_on_voice_event)
	guitar.tempo_changed.connect(func(bpm: float, beats_per_bar: int) -> void:
		_bpm_box.set_value_no_signal(bpm)
		_meter.select(METERS.find(beats_per_bar)))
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
			_voice_msg.text = "Downloading the voice models: %d / %d MB" % [p.done >> 20, p.total >> 20]
	var a: PackedFloat32Array = guitar.analyze(BINS, POINTS)
	_rms = lerpf(_rms, a[0], 1.0 - exp(-delta * 6.0))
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
	var howling := 1.0 if _ducked or not _notches.is_empty() else 0.0
	_alarm = lerpf(_alarm, howling, 1.0 - exp(-delta * (8.0 if howling > _alarm else 1.5)))

	var mat := visual.material as ShaderMaterial
	mat.set_shader_parameter("rms", _rms)
	mat.set_shader_parameter("spectrum", _spectrum)
	mat.set_shader_parameter("wave", _wave)
	mat.set_shader_parameter("alarm", _alarm)
	var on := Color(0.35, 1.0, 0.55) if guitar.is_running() else Color(0.2, 0.2, 0.2)
	(_lamp.get_theme_stylebox("panel") as StyleBoxFlat).bg_color = on.lerp(ALARM, _alarm)
	_pulse = lerpf(_pulse, 0.0, 1.0 - exp(-delta * 6.0))
	_music.add_theme_color_override("font_color", Color(0.95, 0.93, 0.85).lerp(Color(0.95, 0.75, 0.3), _pulse))
	_loop = guitar.loop_state()
	_blink = fmod(_blink + delta * 2.0, 1.0)
	_show_slots()
	_timeline.queue_redraw()


func _on_permission_result(permission: String, granted: bool) -> void:
	if permission == RECORD_AUDIO:
		if granted:
			guitar.start()
		else:
			_info.text = "Guitar Pal needs microphone access."


func _build_ui() -> void:
	var top := VBoxContainer.new()
	top.set_anchors_and_offsets_preset(Control.PRESET_TOP_WIDE, Control.PRESET_MODE_MINSIZE, 24)
	add_child(top)
	_info = _label(top, "Starting…", 22)
	_music = _label(top, "", 34)

	var pedal := PanelContainer.new()
	pedal.set_anchors_and_offsets_preset(Control.PRESET_BOTTOM_WIDE, Control.PRESET_MODE_MINSIZE, 28)
	pedal.grow_vertical = Control.GROW_DIRECTION_BEGIN
	pedal.add_theme_stylebox_override("panel", _box(Color(PEDAL, 0.92), 40, PEDAL.darkened(0.5), 6, 28))
	add_child(pedal)
	var body := VBoxContainer.new()
	body.add_theme_constant_override("separation", 18)
	pedal.add_child(body)

	var head := HBoxContainer.new()
	head.add_theme_constant_override("separation", 16)
	body.add_child(head)
	_lamp = Panel.new()
	_lamp.custom_minimum_size = Vector2(28, 28)
	_lamp.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_lamp.add_theme_stylebox_override("panel", _box(Color(0.2, 0.2, 0.2), 14, Color(0, 0, 0, 0.6), 3, 0))
	head.add_child(_lamp)
	var title := _label(head, "GUITAR PAL", 36)
	title.add_theme_color_override("font_color", Color(0.95, 0.93, 0.85))
	title.autowrap_mode = TextServer.AUTOWRAP_OFF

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
		fold.add_theme_color_override(state, Color(0.95, 0.75, 0.3))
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


func _build_looper(parent: Node) -> void:
	var box := VBoxContainer.new()
	box.add_theme_constant_override("separation", 8)
	parent.add_child(box)
	var caption := _label(box, "LOOPER", 22)
	caption.add_theme_color_override("font_color", Color(0.95, 0.75, 0.3))

	var transport := HBoxContainer.new()
	transport.add_theme_constant_override("separation", 8)
	box.add_child(transport)
	_bpm_box = SpinBox.new()
	_bpm_box.min_value = 30
	_bpm_box.max_value = 300
	_bpm_box.value = 120
	_bpm_box.suffix = "BPM"
	_bpm_box.value_changed.connect(func(_v: float) -> void: _send_tempo())
	transport.add_child(_bpm_box)
	_button(transport, "Tap", _on_tap)
	_button(transport, "Heard", func() -> void:
		if _bpm > 0.0:
			_bpm_box.value = roundf(_bpm))
	_meter = OptionButton.new()
	for m in METERS:
		_meter.add_item("%d/4" % m)
	_meter.select(METERS.find(4))
	_meter.item_selected.connect(func(_i: int) -> void: _send_tempo())
	transport.add_child(_meter)
	var click := CheckButton.new()
	click.text = "Click"
	click.toggled.connect(func(on: bool) -> void: guitar.metronome(on))
	transport.add_child(click)
	var at_end := CheckButton.new()
	at_end.text = "At loop end"
	at_end.tooltip_text = "A chosen loop takes over once the playing one is through, not on the next bar."
	at_end.toggled.connect(func(on: bool) -> void: guitar.loop_switch(on))
	transport.add_child(at_end)
	_button(transport, "Stop", func() -> void: guitar.loop_command("stop", ""))
	_build_voice(box)
	_button(transport, "Clear all", func() -> void:
		guitar.loop_command("reset", "")
		_history.clear())

	var slots := GridContainer.new()
	slots.columns = 4
	slots.add_theme_constant_override("h_separation", 8)
	slots.add_theme_constant_override("v_separation", 8)
	box.add_child(slots)
	for i in SLOT_COLORS.size():
		var b := Button.new()
		b.custom_minimum_size = Vector2(0, 64)
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		b.add_theme_font_size_override("font_size", 22)
		b.button_down.connect(func() -> void: _held_since = Time.get_ticks_msec() / 1000.0)
		b.button_up.connect(func() -> void: _on_slot_released(i))
		slots.add_child(b)
		_slot_buttons.append(b)

	_timeline = Control.new()
	_timeline.custom_minimum_size = Vector2(0, 72)
	_timeline.draw.connect(_draw_timeline)
	box.add_child(_timeline)
	_loop_msg = _label(box, "", 20)

	_rename = AcceptDialog.new()
	_rename.title = "Loop"
	_rename_edit = LineEdit.new()
	_rename.add_child(_rename_edit)
	_rename.add_button("Clear", true, "clear")
	_rename.confirmed.connect(func() -> void:
		if _rename_slot >= 0 and _rename_edit.text.strip_edges() != "":
			guitar.rename_slot(_slot_names[_rename_slot], _rename_edit.text)
			get_tree().create_timer(0.2).timeout.connect(_refresh_slot_names))
	_rename.custom_action.connect(func(action: StringName) -> void:
		if action == "clear" and _rename_slot >= 0:
			guitar.loop_command("clear", _slot_names[_rename_slot])
		_rename.hide())
	add_child(_rename)


func _button(parent: Node, text: String, on_press: Callable) -> Button:
	var b := Button.new()
	b.text = text
	b.pressed.connect(on_press)
	parent.add_child(b)
	return b


func _send_tempo() -> void:
	guitar.loop_tempo(_bpm_box.value, METERS[maxi(_meter.selected, 0)])


## Tapped tempo: the mean of the last few taps, a new count after a pause of 2 s.
func _on_tap() -> void:
	var now := Time.get_ticks_msec() / 1000.0
	if not _taps.is_empty() and now - _taps[-1] > 2.0:
		_taps.clear()
	_taps.append(now)
	_taps = _taps.slice(-5)
	if _taps.size() >= 2:
		_bpm_box.value = roundf(60.0 * (_taps.size() - 1) / (_taps[-1] - _taps[0]))


func _on_slot_released(i: int) -> void:
	if i >= _slot_names.size():
		return
	if Time.get_ticks_msec() / 1000.0 - _held_since >= HOLD_S:
		_rename_slot = i
		_rename_edit.text = _slot_names[i]
		_rename.popup_centered(Vector2i(420, 160))
	else:
		guitar.loop_command("select", _slot_names[i])


func _refresh_slot_names() -> void:
	_slot_names = guitar.slot_names()


## Empty: outlined. Recorded: filled. Playing: bright. Recording: red. Queued: blinking.
func _show_slots() -> void:
	var bars: PackedInt32Array = _loop.get("slot_bars", PackedInt32Array())
	for i in _slot_buttons.size():
		var b := _slot_buttons[i]
		var c: Color = SLOT_COLORS[i]
		var n := bars[i] if i < bars.size() else 0
		var name := _slot_names[i] if i < _slot_names.size() else ""
		b.text = name if n == 0 else "%s  %d" % [name, n]
		var bg := Color(0.05, 0.07, 0.07) if n == 0 else c.darkened(0.35)
		var border := c
		if _loop.get("playing", -1) == i:
			bg = c.lightened(0.1)
		if _loop.get("queued", -1) == i and _blink < 0.5:
			bg = c.lightened(0.3)
		if _loop.get("recording", -1) == i:
			border = ALARM
			bg = ALARM.darkened(0.5) if _blink < 0.5 or _loop.get("counting_in", false) else bg
		var style := _box(bg, 12, border, 4, 8)
		for state in ["normal", "hover", "pressed", "focus"]:
			b.add_theme_stylebox_override(state, style)
		b.add_theme_color_override("font_color", Color(0.05, 0.05, 0.05) if n > 0 else c)
		b.add_theme_color_override("font_hover_color", Color(0.05, 0.05, 0.05) if n > 0 else c)


## What played, newest at the right; in the playing loop how far it is, the beats of the bar and a countdown.
func _draw_timeline() -> void:
	var w := _timeline.size.x
	var h := _timeline.size.y
	_timeline.draw_rect(Rect2(0, 0, w, h), Color(0, 0, 0, 0.35))
	var bars: PackedInt32Array = _loop.get("slot_bars", PackedInt32Array())
	var total := 0
	for s in _history:
		total += maxi(bars[s] if s < bars.size() else 0, 1)
	var x := 0.0
	var per_bar := w / maxf(total, 8.0)
	var font := ThemeDB.fallback_font
	for k in _history.size():
		var s := _history[k]
		var bw := per_bar * maxi(bars[s] if s < bars.size() else 0, 1)
		var c: Color = SLOT_COLORS[s]
		var last: bool = k == _history.size() - 1 and _loop.get("playing", -1) == s
		_timeline.draw_rect(Rect2(x + 1, 6, bw - 2, h - 30), c.darkened(0.0 if last else 0.45))
		if last and _loop.get("bars", 0) > 0:
			var bpb: int = maxi(_loop.get("beats_per_bar", 4), 1)
			var done: float = (_loop.bar + (_loop.beat + _loop.beat_phase) / bpb) / float(_loop.bars)
			_timeline.draw_rect(Rect2(x + 1, 6, (bw - 2) * done, h - 30), Color(1, 1, 1, 0.35))
			_timeline.draw_string(font, Vector2(x + 6, h - 34), "%d/%d" % [_loop.bar + 1, _loop.bars],
				HORIZONTAL_ALIGNMENT_LEFT, -1, 18, Color(0, 0, 0))
		x += bw
	if _loop.get("running", false):
		var bpb: int = maxi(_loop.get("beats_per_bar", 4), 1)
		for b in bpb:
			var on: bool = b == _loop.get("beat", 0)
			_timeline.draw_circle(Vector2(12 + b * 22, h - 10), 7.0, Color(0.95, 0.75, 0.3) if on else Color(0.3, 0.3, 0.3))
		var q: int = _loop.get("queued", -1)
		var beats: int = _loop.get("switch_in_beats", -1)
		if q >= 0 and q < _slot_names.size() and beats >= 0 and beats < bpb:
			_timeline.draw_string(font, Vector2(24 + bpb * 22, h - 2), "→ %s in %d" % [_slot_names[q], beats + 1],
				HORIZONTAL_ALIGNMENT_LEFT, -1, 20, SLOT_COLORS[q])


func _on_loop_event(kind: String, slot: int, bars: int, why: String) -> void:
	var name := _slot_names[slot] if slot >= 0 and slot < _slot_names.size() else ""
	match kind:
		"count_in":
			_loop_msg.text = "Count-in, then %s records" % name
		"recording":
			_loop_msg.text = "Recording %s: tap it again to end on the next bar" % name
		"recorded":
			_loop_msg.text = "%s: %d bars" % [name, bars]
		"playing":
			_history.append(slot)
			_history = _history.slice(-HISTORY)
			_loop_msg.text = ""
		"queued":
			_loop_msg.text = "%s next" % name
		"stopped":
			_loop_msg.text = "Stopped"
		"cleared":
			_loop_msg.text = "%s cleared" % name
		"refused":
			var reasons := {
				"empty": "%s is empty" % name,
				"busy": "Over the loudspeaker nothing records while a loop plays: use headphones",
				"tempo": "The tempo is fixed while loops exist: Clear all first",
				"slot": "No such loop",
			}
			_loop_msg.text = reasons.get(why, why)


## A labelled row of faders.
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
	voice.tooltip_text = "Say a loop's name to record or play it, \"stop\", \"130 BPM\", ... (first use: 700 MB download)."
	voice.toggled.connect(func(on: bool) -> void:
		if on:
			_voice_msg.text = "Starting the voice ..."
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
	match kind:
		"downloading":
			_voice_msg.text = "Downloading the voice models ..."
		"ready":
			_voice_msg.text = "Listening"
		"heard":
			_voice_msg.text = ("Heard: %s" if understood else "Heard, no command: %s") % text
			print("guitar_pal: heard \"%s\"%s" % [text, "" if understood else " (no command)"])
		"failed":
			_voice_msg.text = "Voice: " + text
			printerr("guitar_pal: voice: ", text)


func _group(parent: Node, group: Array) -> Control:
	var box := VBoxContainer.new()
	parent.add_child(box)
	var caption := _label(box, group[0], 22)
	caption.add_theme_color_override("font_color", Color(0.95, 0.75, 0.3))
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
	slider.value = r[2]
	slider.custom_minimum_size = Vector2(80, 230)
	slider.size_flags_horizontal = Control.SIZE_SHRINK_CENTER
	slider.add_theme_stylebox_override("slider", _box(Color(0.04, 0.05, 0.05), 6, Color(0, 0, 0, 0), 0, 0, 5))
	var fill := _box(Color(0.95, 0.75, 0.3), 6, Color(0, 0, 0, 0), 0, 0, 5)
	slider.add_theme_stylebox_override("grabber_area", fill)
	slider.add_theme_stylebox_override("grabber_area_highlight", fill)
	var cap := _cap()
	slider.add_theme_icon_override("grabber", cap)
	slider.add_theme_icon_override("grabber_highlight", cap)
	col.add_child(slider)
	var caption := _label(col, text, 20)
	caption.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	var show := func(v: float) -> void: shown.text = _fmt(v, unit, r)
	show.call(r[2])
	slider.value_changed.connect(func(v: float) -> void:
		show.call(v)
		guitar.set_knob(knob, v))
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
		_info.text += "\nBluetooth output is too late to play along: use a cable or the loudspeaker."
	for knob in _faders:
		guitar.set_knob(knob, _faders[knob].value)
	_refresh_slot_names()
	_history.clear()
	_send_tempo()


func _on_guard(on: bool) -> void:
	_notches.clear()
	_ducked = false
	_status.text = "Loudspeaker: feedback guard on" if on else "Headphones"


func _on_notch(freq: float, depth_db: float) -> void:
	_notches[int(freq)] = depth_db
	_show_status()


func _on_released(freq: float) -> void:
	_notches.erase(int(freq))
	_show_status()


func _show_status() -> void:
	if _ducked:
		_status.text = "Feedback! Turned down: move the phone away from the guitar."
	elif _notches.is_empty():
		_status.text = "Loudspeaker: feedback guard on"
	else:
		var parts: PackedStringArray = []
		for f in _notches:
			parts.append("%.1f kHz" % (f / 1000.0) if f >= 1000 else "%d Hz" % f)
		_status.text = "Feedback held down: " + ", ".join(parts)


func _on_note(note_name: String, _midi: int, cents: float) -> void:
	_note = "%s %+d¢" % [note_name, roundi(cents)]
	_show_music()


func _on_note_off(_midi: int) -> void:
	_note = ""
	_show_music()


func _on_chord(chord_name: String) -> void:
	_chord = chord_name
	_show_music()


func _on_beat(bpm: float) -> void:
	_bpm = bpm
	_pulse = 1.0
	_show_music()


func _show_music() -> void:
	var parts: PackedStringArray = []
	for part in [_note, _chord, "%d BPM" % roundi(_bpm) if _bpm > 0.0 else ""]:
		if part != "":
			parts.append(part)
	_music.text = "   ·   ".join(parts)
