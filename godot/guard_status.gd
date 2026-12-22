extends Label
## What the howl guard is doing, in one small line.

const Ui = preload("res://ui.gd")
## Seconds it counts as howling after the guard last struck or deepened a notch; resting notches stay quiet.
const STRUCK_S := 1.5
var _notches := {}
var _ducked := false
var _howl_left := 0.0


func setup(guitar: Node) -> void:
	Ui.style_label(self)
	autowrap_mode = TextServer.AUTOWRAP_OFF
	text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	add_theme_font_size_override("font_size", 18)
	guitar.guard.connect(_on_guard)
	guitar.notch.connect(_on_notch)
	guitar.released.connect(_on_released)
	guitar.duck.connect(func(db: float) -> void:
		_ducked = db < 0.0
		_refresh())


func howling() -> bool:
	return _ducked or _howl_left > 0.0


func _process(delta: float) -> void:
	_howl_left = maxf(0.0, _howl_left - delta)


func _on_guard(on: bool) -> void:
	_notches.clear()
	_ducked = false
	text = "Speaker: howl guard on" if on else "Headphones"


func _on_notch(freq: float, depth_db: float) -> void:
	_notches[int(freq)] = depth_db
	_howl_left = STRUCK_S
	_refresh()


func _on_released(freq: float) -> void:
	_notches.erase(int(freq))
	_refresh()


func _refresh() -> void:
	if _ducked:
		text = "Howling! Move the phone away."
	elif _notches.is_empty():
		text = "Speaker: howl guard on"
	else:
		var parts: PackedStringArray = []
		for f in _notches:
			parts.append("%.1f kHz" % (f / 1000.0) if f >= 1000 else "%d Hz" % f)
		text = "Howl damped: " + ", ".join(parts)
