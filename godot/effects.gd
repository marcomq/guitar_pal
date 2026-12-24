extends VBoxContainer
## The effect faders, and the switch that turns hall and echo off.

const Ui = preload("res://ui.gd")
## Groups of [knob, label, unit]; unit "" shows 0..10, "volume" dB with "Off" at the bottom.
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
	["OUTPUT", [
		["low_db", "Low", "dB"],
		["high_db", "High", "dB"],
		["output_gain_db", "Volume", "volume"],
	]],
]
var _guitar: Node
var _faders := {}
## Hall and echo on or off; shown next to the "EFFECTS" fold, so it can be reached while that is closed.
var on_switch: CheckButton

## A fader or the switch was moved.
signal changed


## `knobs`: the values saved last; a knob missing there starts at its default.
func setup(guitar: Node, knobs: Dictionary) -> void:
	_guitar = guitar
	on_switch = CheckButton.new()
	on_switch.button_pressed = knobs.get("effects", 1.0) > 0.5
	on_switch.text = "On" if on_switch.button_pressed else "Off"
	on_switch.toggled.connect(func(on: bool) -> void:
		on_switch.text = "On" if on else "Off"
		_guitar.set_knob("effects", float(on))
		changed.emit())
	# A finger that misses a fader must not scroll the page.
	mouse_filter = Control.MOUSE_FILTER_STOP
	add_theme_constant_override("separation", 18)
	_group(self, GROUPS[0], knobs).size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var lower := Ui.row(self, 20)
	for g in GROUPS.slice(1):
		var box := _group(lower, g, knobs)
		box.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		box.size_flags_stretch_ratio = g[1].size()


func values() -> Dictionary:
	var out := {"effects": float(on_switch.button_pressed)}
	for knob in _faders:
		out[knob] = (_faders[knob] as Slider).value
	return out


## Hands every knob to the engine, which starts with its own defaults.
func send() -> void:
	_guitar.set_knob("effects", float(on_switch.button_pressed))
	for knob in _faders:
		_guitar.set_knob(knob, _faders[knob].value)


func restore_defaults() -> void:
	on_switch.button_pressed = true
	for knob in _faders:
		var r: PackedFloat32Array = _guitar.knob_range(knob)
		if r.size() == 3:
			(_faders[knob] as Slider).value = r[2]


func _group(parent: Node, group: Array, knobs: Dictionary) -> Control:
	var box := VBoxContainer.new()
	parent.add_child(box)
	var caption := Ui.label(box, group[0])
	caption.add_theme_color_override("font_color", Ui.GOLD)
	var row := Ui.row(box, 4)
	for f in group[1]:
		row.add_child(_fader(f[0], f[1], f[2], knobs))
	return box


func _fader(knob: String, text: String, unit: String, knobs: Dictionary) -> Control:
	var r: PackedFloat32Array = _guitar.knob_range(knob)
	var col := VBoxContainer.new()
	col.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	col.add_theme_constant_override("separation", 6)
	var shown := Ui.label(col, "")
	shown.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	var slider := VSlider.new()
	slider.min_value = r[0]
	slider.max_value = r[1]
	slider.step = 1.0 if unit == "volume" else (r[1] - r[0]) / 200.0
	slider.value = knobs.get(knob, r[2])
	slider.custom_minimum_size = Vector2(80, 230)
	slider.size_flags_horizontal = Control.SIZE_SHRINK_CENTER
	slider.add_theme_stylebox_override("slider", Ui.box(Color(0.04, 0.05, 0.05), 6, Color(0, 0, 0, 0), 0, 0, 5))
	var fill := Ui.box(Ui.GOLD, 6, Color(0, 0, 0, 0), 0, 0, 5)
	slider.add_theme_stylebox_override("grabber_area", fill)
	slider.add_theme_stylebox_override("grabber_area_highlight", fill)
	var cap := _cap()
	slider.add_theme_icon_override("grabber", cap)
	slider.add_theme_icon_override("grabber_highlight", cap)
	col.add_child(slider)
	var caption := Ui.label(col, text, 20)
	caption.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	var show := func(v: float) -> void: shown.text = _fmt(v, unit, r)
	show.call(slider.value)
	slider.value_changed.connect(func(v: float) -> void:
		show.call(v)
		_guitar.set_knob(knob, v)
		changed.emit())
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
		"volume":
			return "Off" if v <= r[0] else "%+d" % roundi(v)
	return "%.1f" % (10.0 * (v - r[0]) / (r[1] - r[0]))


## A fader cap: a light block with a dark line across.
func _cap() -> Texture2D:
	var img := Image.create(64, 32, false, Image.FORMAT_RGBA8)
	img.fill(Color(0.88, 0.88, 0.84))
	img.fill_rect(Rect2i(0, 0, 64, 3), Color(1, 1, 1))
	img.fill_rect(Rect2i(0, 29, 64, 3), Color(0.45, 0.45, 0.42))
	img.fill_rect(Rect2i(5, 14, 54, 4), Color(0.1, 0.1, 0.1))
	return ImageTexture.create_from_image(img)
