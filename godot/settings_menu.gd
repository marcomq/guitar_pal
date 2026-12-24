extends AcceptDialog
## Everything under ⚙: how takes are cut, the click, the pedal, and "back to default".

const Ui = preload("res://ui.gd")
const KeyButton = preload("res://key_button.gd")
const Pedal = preload("res://pedal.gd")
const Stepper = preload("res://stepper.gd")
const METERS := [2, 3, 4, 5, 6, 7]
## The app's settings, only read here; `changed` asks to set one.
var _settings: Dictionary
var _controls := {}
var _delay: Label
var _mic: OptionButton
## The microphones to choose from, as in `_mic`.
var _mics := PackedStringArray()

signal changed(key: String, value: Variant)
signal mic_chosen(source: String)
signal delete_all
signal measure_delay
signal restore_defaults


func setup(settings: Dictionary) -> void:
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
	_build_mic(box)
	_check(box, "quantize", "Round to whole bars (auto-quantize)")
	_check(box, "repeats", "Detect repeats")
	_check(box, "endless", "Endless song (intro only the first time)")
	_check(box, "fade_out", "Fade out on Stop (tap again to cut it short)")
	_check(box, "monitor", "Hear the guitar live (headphones)")

	var delay_row := HBoxContainer.new()
	box.add_child(delay_row)
	_delay = Ui.label(delay_row, "")
	_delay.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	Ui.button(delay_row, "Measure …", func() -> void:
		hide()
		measure_delay.emit())

	_build_meter(box)

	_number(box, "Slowest tempo", "min_bpm", 40, 200)
	_number(box, "Fastest tempo", "max_bpm", 60, 300)
	# The slowest tempo is never above the fastest: the other one goes along.
	_controls.min_bpm.value_changed.connect(func(v: int) -> void:
		_controls.max_bpm.value = maxi(_controls.max_bpm.value, v))
	_controls.max_bpm.value_changed.connect(func(v: int) -> void:
		_controls.min_bpm.value = mini(_controls.min_bpm.value, v))

	_check(box, "fallback", "Fallback: count-in, then whole bars")
	_number(box, "Metronome, count-in", "bpm", 40, 240)
	_number(box, "Longest recording", "take_minutes", 1, 30, "%d min")
	Ui.label(box, "Uses 23 MB of memory per minute. Of a longer take, only the end is kept.", 20)

	_build_pedal(box)

	Ui.button(box, "Delete all parts", func() -> void:
		hide()
		delete_all.emit(), Vector2(0, 72))
	Ui.button(box, "Restore defaults", func() -> void: restore_defaults.emit(), Vector2(0, 80))


func open() -> void:
	refresh()
	popup_centered(Vector2i(640, 1000))


func show_delay(text: String) -> void:
	_delay.text = "Sound delay: " + text


## `names`: what to call each of `sources`.
func show_mics(sources: PackedStringArray, names: PackedStringArray) -> void:
	if sources != _mics:
		_mics = sources
		_mic.clear()
		for mic_name in names:
			_mic.add_item(mic_name)
	_show_mic()


## The one chosen, or while it is not connected the first, which is used instead.
func _show_mic() -> void:
	if not _mics.is_empty():
		_mic.select(maxi(_mics.find(_settings.mic_source), 0))


## The controls show the settings, without sending them again.
func refresh() -> void:
	_show_mic()
	dialog_close_on_escape = true
	for key in _controls:
		var c: Control = _controls[key]
		var v = _settings.get(key)
		if c is KeyButton:
			(c as KeyButton).show_key(v)
		elif c is CheckButton:
			(c as CheckButton).set_pressed_no_signal(v)
		elif c is Stepper:
			(c as Stepper).show_value(roundi(v))
		elif c is OptionButton:
			(c as OptionButton).select(maxi(METERS.find(v), 0))


func _build_mic(parent: Node) -> void:
	var row := HBoxContainer.new()
	parent.add_child(row)
	Ui.row_label(row, "Microphone")
	_mic = OptionButton.new()
	_mic.custom_minimum_size.y = Ui.CONTROL_HEIGHT
	_mic.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_mic.fit_to_longest_item = false
	_mic.text_overrun_behavior = TextServer.OVERRUN_TRIM_ELLIPSIS
	_mic.item_selected.connect(func(i: int) -> void: mic_chosen.emit(_mics[i]))
	row.add_child(_mic)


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
			dialog_close_on_escape = false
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


func _number(parent: Node, text: String, key: String, lo: int, hi: int, format := "%d BPM") -> void:
	var row := HBoxContainer.new()
	parent.add_child(row)
	Ui.row_label(row, text).size_flags_horizontal = Control.SIZE_EXPAND_FILL
	var s := Stepper.new()
	s.custom_minimum_size.x = 350
	s.setup(format, lo, hi, roundi(_settings[key]))
	s.value_changed.connect(func(v: int) -> void: changed.emit(key, float(v)))
	row.add_child(s)
	_controls[key] = s
