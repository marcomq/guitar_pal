extends AcceptDialog
## Everything under ⚙: how takes are cut, the click, the pedal, the voice, and "back to default".

const Ui = preload("res://ui.gd")
const KeyButton = preload("res://key_button.gd")
const Pedal = preload("res://pedal.gd")
const METERS := [2, 3, 4, 5, 6, 7]
var _guitar: Node
## The app's settings, only read here; `changed` asks to set one.
var _settings: Dictionary
var _controls := {}
var _voice_msg: Label
var _downloading := false

signal changed(key: String, value: Variant)
signal delete_all
signal restore_defaults


func setup(guitar: Node, settings: Dictionary) -> void:
	_guitar = guitar
	_settings = settings
	title = "Settings"
	ok_button_text = "Done"
	var scroll := ScrollContainer.new()
	scroll.custom_minimum_size = Vector2(600, 900)
	add_child(scroll)
	var box := VBoxContainer.new()
	box.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	box.add_theme_constant_override("separation", 14)
	scroll.add_child(box)
	_check(box, "quantize", "Round to whole bars (auto-quantize)")
	_check(box, "repeats", "Detect repeats")
	_check(box, "endless", "Endless song (intro only the first time)")
	_check(box, "metronome", "Click (metronome)")
	_check(box, "fade_out", "Fade out on Stop (tap again to cut it short)")
	_check(box, "monitor", "Hear the guitar through the speaker (may howl)")

	_build_meter(box)

	var range_row := HBoxContainer.new()
	box.add_child(range_row)
	Ui.row_label(range_row, "Tempo from").size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_spin(range_row, "min_bpm", 40, 200)
	Ui.row_label(range_row, "to")
	_spin(range_row, "max_bpm", 60, 300)

	_check(box, "fallback", "Fallback: count-in, then whole bars")
	var bpm_row := HBoxContainer.new()
	box.add_child(bpm_row)
	Ui.row_label(bpm_row, "Fallback tempo").size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_spin(bpm_row, "bpm", 40, 240)

	var length_row := HBoxContainer.new()
	box.add_child(length_row)
	Ui.row_label(length_row, "Longest recording").size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_spin(length_row, "take_minutes", 1, 30, "min")
	Ui.label(box, "Uses 23 MB of memory per minute. Of a longer take, only the end is kept.", 20)

	_build_pedal(box)
	if _guitar.has_voice():
		_build_voice(box)

	Ui.button(box, "Delete all parts", func() -> void:
		hide()
		delete_all.emit(), Vector2(0, 72))
	Ui.button(box, "Restore defaults", func() -> void: restore_defaults.emit(), Vector2(0, 80))
	guitar.voice_event.connect(_on_voice_event)


func open() -> void:
	refresh()
	popup_centered(Vector2i(640, 1000))


func _process(_delta: float) -> void:
	if _downloading:
		var p: Dictionary = _guitar.voice_progress()
		if p.total > 0:
			_voice_msg.text = "Loading the voice models: %d / %d MB" % [p.done >> 20, p.total >> 20]


## The controls show the settings, without sending them again.
func refresh() -> void:
	for key in _controls:
		var c: Control = _controls[key]
		var v = _settings.get(key)
		if c is KeyButton:
			(c as KeyButton).show_key(v)
		elif c is CheckButton:
			(c as CheckButton).set_pressed_no_signal(v)
		elif c is SpinBox:
			(c as SpinBox).set_value_no_signal(v)
		elif c is OptionButton:
			(c as OptionButton).select(maxi(METERS.find(v), 0))


func _build_meter(parent: Node) -> void:
	var row := HBoxContainer.new()
	parent.add_child(row)
	Ui.row_label(row, "Time signature").size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var meter := OptionButton.new()
	meter.custom_minimum_size.y = Ui.CONTROL_HEIGHT
	for m in METERS:
		meter.add_item("%d/4" % m)
	meter.item_selected.connect(func(i: int) -> void: changed.emit("beats_per_bar", METERS[i]))
	row.add_child(meter)
	_controls["beats_per_bar"] = meter


func _build_pedal(parent: Node) -> void:
	Ui.label(parent, "Bluetooth pedal or keyboard: tap a key below to change it.", 20)
	for action in Pedal.ACTIONS:
		var row := HBoxContainer.new()
		parent.add_child(row)
		Ui.row_label(row, Pedal.ACTIONS[action]).size_flags_horizontal = Control.SIZE_EXPAND_FILL
		var button := KeyButton.new()
		button.key_chosen.connect(func(key: Key) -> void: _choose_key(action, key))
		button.waiting.connect(func() -> void:
			for other in Pedal.ACTIONS:
				_controls[other].give_up())
		row.add_child(button)
		_controls[action] = button


## A key does one thing: the action that had it before has none.
func _choose_key(action: String, key: Key) -> void:
	for other in Pedal.ACTIONS:
		if other != action and _settings[other] == key:
			changed.emit(other, KEY_NONE)
	changed.emit(action, key)
	refresh()


func _check(parent: Node, key: String, text: String) -> void:
	var c := CheckButton.new()
	c.text = text
	c.custom_minimum_size.y = Ui.CONTROL_HEIGHT
	c.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	c.toggled.connect(func(on: bool) -> void: changed.emit(key, on))
	parent.add_child(c)
	_controls[key] = c


func _spin(parent: Node, key: String, lo: float, hi: float, unit := "BPM") -> void:
	var s := SpinBox.new()
	s.min_value = lo
	s.max_value = hi
	s.suffix = unit
	s.custom_minimum_size = Vector2(170, Ui.CONTROL_HEIGHT)
	s.value_changed.connect(func(v: float) -> void: changed.emit(key, v))
	parent.add_child(s)
	_controls[key] = s


func _build_voice(parent: Node) -> void:
	var row := Ui.row(parent, 8)
	var voice := CheckButton.new()
	voice.text = "Voice"
	voice.tooltip_text = "Record and play parts by voice (700 MB download the first time)."
	voice.toggled.connect(func(on: bool) -> void:
		if on:
			_voice_msg.text = "Starting voice …"
			_guitar.start_voice(OS.get_user_data_dir().path_join("models"))
		else:
			_downloading = false
			_voice_msg.text = ""
			_guitar.stop_voice())
	row.add_child(voice)
	var wake := CheckButton.new()
	wake.text = "Only after \"Pal\""
	wake.toggled.connect(func(on: bool) -> void: _guitar.voice_wake(on))
	row.add_child(wake)
	_voice_msg = Ui.label(parent, "", 20)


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
