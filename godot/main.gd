extends Control
## The knobs as sliders, built from GuitarNode.knob_names(); the guard's reports as a status line.

const RECORD_AUDIO := "android.permission.RECORD_AUDIO"
const LABELS := {
	"input_gain_db": "Eingang (dB)",
	"output_gain_db": "Ausgang (dB)",
	"reverb_mix": "Hall: Dry/Wet",
	"room": "Hall: Raum",
	"decay_s": "Hall: Nachhall (s)",
	"tone": "Hall: Klang",
	"predelay_ms": "Hall: Pre-Delay (ms)",
	"echo_mix": "Echo: Anteil",
	"echo_ms": "Echo: Zeit (ms)",
	"echo_feedback": "Echo: Wiederholungen",
	"echo_tone": "Echo: Klang",
}

@onready var guitar: Node = $Guitar
var _info: Label
var _status: Label
var _latency: Label
var _notches := {}


func _ready() -> void:
	_build_ui()
	guitar.started.connect(_on_started)
	guitar.failed.connect(func(msg: String) -> void:
		printerr("guitar_pal: ", msg)
		_info.text = "Fehler: " + msg)
	guitar.guard.connect(_on_guard)
	guitar.notch.connect(_on_notch)
	guitar.released.connect(_on_released)
	guitar.duck.connect(func(db: float) -> void: _show_status("Notbremse: %.0f dB" % db if db < 0.0 else ""))
	if OS.get_name() == "Android":
		get_tree().on_request_permissions_result.connect(_on_permission_result)
		if OS.request_permission(RECORD_AUDIO):
			guitar.start()
	else:
		guitar.start()


func _process(_delta: float) -> void:
	if guitar.is_running():
		_latency.text = "Puffer: %.1f ms" % guitar.buffer_ms()


func _on_permission_result(permission: String, granted: bool) -> void:
	if permission == RECORD_AUDIO:
		if granted:
			guitar.start()
		else:
			_info.text = "Ohne Mikrofon-Erlaubnis geht es nicht."


func _build_ui() -> void:
	var scroll := ScrollContainer.new()
	scroll.set_anchors_preset(Control.PRESET_FULL_RECT)
	add_child(scroll)
	var box := VBoxContainer.new()
	box.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	box.add_theme_constant_override("separation", 12)
	scroll.add_child(box)
	_info = _label(box, "Starte…")
	_latency = _label(box, "")
	_status = _label(box, "")
	for name in guitar.knob_names():
		var r: PackedFloat32Array = guitar.knob_range(name)
		var value := _label(box, "")
		var slider := HSlider.new()
		slider.min_value = r[0]
		slider.max_value = r[1]
		slider.step = (r[1] - r[0]) / 200.0
		slider.value = r[2]
		slider.custom_minimum_size = Vector2(0, 56)
		slider.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		var show := func(v: float) -> void: value.text = "%s: %s" % [LABELS.get(name, name), _fmt(v)]
		show.call(r[2])
		slider.value_changed.connect(func(v: float) -> void:
			show.call(v)
			guitar.set_knob(name, v))
		box.add_child(slider)


func _label(parent: Node, text: String) -> Label:
	var l := Label.new()
	l.text = text
	l.add_theme_font_size_override("font_size", 28)
	l.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	parent.add_child(l)
	return l


func _fmt(v: float) -> String:
	return "%.2f" % v if absf(v) < 10.0 else "%.0f" % v


func _on_started(mic: String, sample_rate: int, bluetooth: bool) -> void:
	_info.text = "Mikrofon: %s, %d Hz" % [mic, sample_rate]
	print("guitar_pal: started, ", _info.text)
	if bluetooth:
		_info.text += "\nBluetooth-Ausgabe: zu spät zum Mitspielen, besser Kabel oder Lautsprecher."


func _on_guard(on: bool) -> void:
	_notches.clear()
	_show_status("Rückkopplungsschutz an (Lautsprecher)" if on else "Kopfhörer: Rückkopplungsschutz aus")


func _on_notch(freq: float, depth_db: float) -> void:
	_notches[int(freq)] = depth_db
	_show_status("")


func _on_released(freq: float) -> void:
	_notches.erase(int(freq))
	_show_status("")


func _show_status(extra: String) -> void:
	var parts: PackedStringArray = []
	for f in _notches:
		parts.append("%.1f kHz −%.0f dB" % [f / 1000.0, _notches[f]] if f >= 1000 else "%d Hz −%.0f dB" % [f, _notches[f]])
	var text := ("Rückkopplung gedämpft: " + ", ".join(parts)) if parts.size() > 0 else ""
	if extra != "":
		text = extra if text == "" else extra + "\n" + text
	_status.text = text
