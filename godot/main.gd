extends Control
## A flower that moves with the sound (flower.gdshader) above an effect pedal with one fader per knob of
## GuitarNode, in groups. Ranges and defaults come from the knobs (fx::params::KNOBS). At the top, what is
## played: the note and how far off it is, the chord, the tempo, lit up on each beat.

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
	]],
]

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


func _ready() -> void:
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
	if OS.get_name() == "Android":
		get_tree().on_request_permissions_result.connect(_on_permission_result)
		if OS.request_permission(RECORD_AUDIO):
			guitar.start()
	else:
		guitar.start()


func _process(delta: float) -> void:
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

	var hall := _group(body, GROUPS[0])
	hall.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var lower := HBoxContainer.new()
	lower.add_theme_constant_override("separation", 20)
	body.add_child(lower)
	for g in GROUPS.slice(1):
		_group(lower, g).size_flags_horizontal = Control.SIZE_EXPAND_FILL

	_status = _label(body, "", 22)
	_status.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER


## A labelled row of faders.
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
