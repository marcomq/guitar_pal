extends AcceptDialog
## Tunes the guitar, standard tuning: finds the string by itself and shows how far it is off.

const Ui = preload("res://ui.gd")
const STRINGS := {"E2": 82.41, "A2": 110.0, "D3": 146.83, "G3": 196.0, "B3": 246.94, "E4": 329.63}
const NOTES := ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
## Less clear than this is noise or a chord.
const CLEAR := 0.9
## The middle one of so many readings counts, so a single slip doesn't show.
const READINGS := 5
const IN_TUNE_CENTS := 5.0
const SCALE_CENTS := 50.0
const SILENT_S := 1.5
const GREEN := Color(0.35, 1.0, 0.55)
var _recent: Array[float] = []
var _silent := 0.0
## The string heard, or "", and how many cents it is off.
var _string := ""
var _cents := 0.0
var _names := {}
var _note: Label
var _advice: Label
var _scale := Control.new()


func setup(guitar: Node) -> void:
	title = "Tuner"
	ok_button_text = "Close"
	var box := Ui.column(self, 18)
	var row := Ui.row(box)
	for name in STRINGS:
		var l := Ui.row_label(row, name.left(1))
		l.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		l.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
		l.add_theme_font_size_override("font_size", 44)
		_names[name] = l
	_scale.custom_minimum_size = Vector2(560, 130)
	_scale.draw.connect(_draw_scale)
	box.add_child(_scale)
	_advice = Ui.dialog_label(box, "", 36)
	_note = Ui.dialog_label(box, "", 22)
	for l in [_advice, _note]:
		l.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	guitar.pitch.connect(_on_pitch)
	_show()


func open() -> void:
	_forget()
	popup_centered(Vector2i(640, 480))


func _process(delta: float) -> void:
	if visible and _string != "":
		_silent += delta
		if _silent > SILENT_S:
			_forget()


func _forget() -> void:
	_recent.clear()
	_string = ""
	_show()


func _on_pitch(freq: float, clarity: float) -> void:
	if not visible or clarity < CLEAR or freq <= 0.0:
		return
	_silent = 0.0
	_recent.append(freq)
	_recent = _recent.slice(-READINGS)
	var sorted := _recent.duplicate()
	sorted.sort()
	var heard: float = sorted[sorted.size() / 2]
	for name in STRINGS:
		if _string == "" or absf(cents(heard, STRINGS[name])) < absf(cents(heard, STRINGS[_string])):
			_string = name
	_cents = cents(heard, STRINGS[_string])
	_show(heard)


static func cents(freq: float, from: float) -> float:
	return 1200.0 * log(freq / from) / log(2.0)


static func note_name(freq: float) -> String:
	var n := roundi(69.0 + 12.0 * log(freq / 440.0) / log(2.0))
	return "%s%d" % [NOTES[posmod(n, 12)], floori(n / 12.0) - 1]


func _in_tune() -> bool:
	return absf(_cents) <= IN_TUNE_CENTS


func _show(heard := 0.0) -> void:
	for name in _names:
		var color := Color(Ui.CREAM, 0.35)
		if name == _string:
			color = GREEN if _in_tune() else Ui.GOLD
		_names[name].add_theme_color_override("font_color", color)
	if _string == "":
		_advice.text = "Play one string"
		_note.text = "E A D G B E"
	else:
		_advice.text = "In tune" if _in_tune() else "Too low: tighten ↑" if _cents < 0.0 else "Too high: loosen ↓"
		_note.text = "%s string, heard %s, %.1f Hz, %+d cents" % [_string, note_name(heard), heard, roundi(_cents)]
	_scale.queue_redraw()


func _draw_scale() -> void:
	var size := _scale.size
	var x := func(c: float) -> float: return size.x * (0.5 + 0.45 * c / SCALE_CENTS)
	_scale.draw_rect(Rect2(x.call(-IN_TUNE_CENTS), 0, x.call(IN_TUNE_CENTS) - x.call(-IN_TUNE_CENTS), size.y),
		Color(GREEN, 0.2))
	for c in range(-50, 51, 10):
		var long := 0.6 if c == 0 else 0.35 if c % 50 == 0 else 0.2
		_scale.draw_line(Vector2(x.call(c), size.y), Vector2(x.call(c), size.y * (1.0 - long)), Color(Ui.CREAM, 0.5), 2.0)
	if _string != "":
		var at: float = x.call(clampf(_cents, -SCALE_CENTS, SCALE_CENTS))
		_scale.draw_line(Vector2(at, 0), Vector2(at, size.y), GREEN if _in_tune() else Ui.GOLD, 8.0)
