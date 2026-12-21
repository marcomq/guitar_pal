extends GridContainer

const SLOT_COLORS := [
	Color(0.55, 0.75, 0.95), Color(0.4, 0.8, 0.45), Color(0.95, 0.75, 0.3), Color(0.8, 0.5, 0.9),
	Color(0.95, 0.45, 0.35), Color(0.4, 0.85, 0.85), Color(0.85, 0.85, 0.5), Color(0.75, 0.6, 0.5),
]
var _part_buttons: Array[Button] = []
var _held_since := 0.0

signal selected(slot: int, held: float)


func _init() -> void:
	columns = 2
	add_theme_constant_override("h_separation", 10)
	add_theme_constant_override("v_separation", 10)
	for i in SLOT_COLORS.size():
		var b := Button.new()
		b.custom_minimum_size = Vector2(0, 84)
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		b.add_theme_font_size_override("font_size", 26)
		b.visible = false
		b.button_down.connect(func() -> void: _held_since = Time.get_ticks_msec() / 1000.0)
		b.button_up.connect(func() -> void: selected.emit(i, Time.get_ticks_msec() / 1000.0 - _held_since))
		add_child(b)
		_part_buttons.append(b)

## A part's button: shown once it holds a loop; bright while it plays, blinking while it comes next.
func refresh(state: Dictionary, names: PackedStringArray, blink: float, paint: Callable, cream: Color) -> void:
	for i in _part_buttons.size():
		var b := _part_buttons[i]
		var bars: PackedInt32Array = state.get("slot_bars", PackedInt32Array())
		var n := bars[i] if i < bars.size() and i < names.size() else 0
		b.visible = n > 0
		if n == 0:
			continue
		var c: Color = SLOT_COLORS[i]
		var playing: bool = state.get("playing", -1) == i
		var bg := c.darkened(0.45)
		if playing:
			bg = c.lightened(0.05)
			b.text = "%s   %d / %d" % [names[i], state.get("bar", 0) + 1, n]
		else:
			b.text = "%s   %d bars" % [names[i], n]
		if state.get("queued", -1) == i and blink < 0.5:
			bg = c.lightened(0.3)
		paint.call(b, bg, c)
		var font := Color(0.05, 0.05, 0.05) if playing else cream
		for key in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
			b.add_theme_color_override(key, font)
