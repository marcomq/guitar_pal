extends Button
## Shows the key of a pedal action; tapped, it takes the next key pressed. Esc leaves the old one.

const Ui = preload("res://ui.gd")
var _key := KEY_NONE

signal key_chosen(key: Key)
## Tapped: the next key pressed is for this button.
signal waiting


func _init() -> void:
	custom_minimum_size = Vector2(230, Ui.CONTROL_HEIGHT)
	pressed.connect(func() -> void:
		waiting.emit()
		text = "Press a key …"
		set_process_input(true))


func _ready() -> void:
	set_process_input(false)


## Waits no longer: the key stays as it was.
func give_up() -> void:
	show_key(_key)


func show_key(key: Key) -> void:
	_key = key
	text = OS.get_keycode_string(key) if key != KEY_NONE else "none"
	set_process_input(false)


func _input(event: InputEvent) -> void:
	var key := event as InputEventKey
	if key == null or not key.pressed or key.echo or key.keycode == KEY_NONE:
		return
	get_viewport().set_input_as_handled()
	var chosen := _key if key.keycode == KEY_ESCAPE else key.keycode
	show_key(chosen)
	key_chosen.emit(chosen)
