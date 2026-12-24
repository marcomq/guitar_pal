extends HBoxContainer
## A number between a big − and a big +, made for fingers; held, they go on, after a while faster.

const Ui = preload("res://ui.gd")
const BUTTON_SIZE := Vector2(110, 88)
const HOLD_S := 0.4
const REPEAT_S := 0.08
## After so many steps in one go they get bigger.
const SMALL_STEPS := 15
const BIG_STEP := 5
var min_value := 0
var max_value := 100
var value := 0: set = set_value
var enabled := true: set = _set_enabled
var _format := "%d"
var _wait := 0.0
## Steps made by holding on.
var _held := 0
var _minus: Button
var _plus: Button
var _label: Label

signal value_changed(value: int)


## `format` says how the number reads, as in "%d BPM".
func setup(format: String, lo: int, hi: int, at: int) -> void:
	_format = format
	min_value = lo
	max_value = hi
	_minus = _button("−", -1)
	_label = Ui.row_label(self, "")
	_label.horizontal_alignment = HORIZONTAL_ALIGNMENT_CENTER
	_label.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_plus = _button("+", 1)
	value = at
	_show()


func set_value(v: int) -> void:
	v = clampi(v, min_value, max_value)
	if v == value:
		return
	value = v
	_show()
	value_changed.emit(value)


## Shows `v` without telling anyone.
func show_value(v: int) -> void:
	if v != value:
		set_block_signals(true)
		value = v
		set_block_signals(false)


func _set_enabled(on: bool) -> void:
	enabled = on
	_show()


func _show() -> void:
	if _label != null:
		_label.text = _format % value
		_minus.disabled = not enabled or value <= min_value
		_plus.disabled = not enabled or value >= max_value


func _button(text: String, by: int) -> Button:
	var b := Ui.big(self, text, Ui.PEDAL.lightened(0.1), func() -> void: pass)
	b.custom_minimum_size = BUTTON_SIZE
	b.size_flags_horizontal = Control.SIZE_FILL
	b.add_theme_font_size_override("font_size", 40)
	b.button_down.connect(func() -> void:
		_wait = HOLD_S
		_held = 0)
	# On release, so that a finger that scrolls the page changes nothing.
	b.pressed.connect(func() -> void:
		if _held == 0:
			value += by)
	return b


func _process(delta: float) -> void:
	var by := int(_plus.button_pressed) - int(_minus.button_pressed)
	if by == 0 or not is_visible_in_tree():
		_held = 0
		return
	_wait -= delta
	if _wait <= 0.0:
		_wait = REPEAT_S
		_held += 1
		value += by * (BIG_STEP if _held > SMALL_STEPS else 1)
