extends Node
## The looper by foot: Bluetooth pedals and page turners act as keyboards, so these keys do what the buttons do.
## Only while no dialog is open: those get the keys themselves.

## Each action: the setting that holds its key, and its name on screen.
const ACTIONS := {
	"pedal_record": "Record / Done",
	"pedal_play": "Play song / Stop",
	"pedal_next": "Next part",
	"pedal_layer": "Layer / Done",
}
var _settings: Dictionary

signal pressed(action: String)


func setup(settings: Dictionary) -> void:
	_settings = settings


func _input(event: InputEvent) -> void:
	var key := event as InputEventKey
	if key == null or key.keycode == KEY_NONE:
		return
	for action in ACTIONS:
		if _settings[action] == key.keycode:
			get_viewport().set_input_as_handled()
			if key.pressed and not key.echo:
				pressed.emit(action)
			return
