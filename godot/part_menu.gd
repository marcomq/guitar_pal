extends AcceptDialog
## One part, held on screen: its name and volume, record it again, delete it, write it as a WAV file.

const Ui = preload("res://ui.gd")
var _guitar: Node
var _slot := -1
## The volume the part has.
var _gain := 1.0
var _edit: LineEdit
var _volume: HSlider
var _shown_volume: Label

signal name_changed(slot: int, name: String)
signal volume(slot: int, gain: float)
signal retake(slot: int)
signal delete(slot: int)
signal export(slot: int)


func setup(guitar: Node) -> void:
	_guitar = guitar
	title = "Part"
	ok_button_text = "Close"
	var box := Ui.column(self, 12)
	var names := GridContainer.new()
	names.columns = 3
	box.add_child(names)
	for n in _guitar.part_names():
		Ui.button(names, n, func() -> void: _name_it(n), Vector2(180, 80))
	var own := HBoxContainer.new()
	box.add_child(own)
	_edit = LineEdit.new()
	_edit.placeholder_text = "Own name"
	_edit.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_edit.text_submitted.connect(func(t: String) -> void: _name_it(t))
	own.add_child(_edit)
	Ui.button(own, "OK", func() -> void: _name_it(_edit.text))
	_build_volume(box)
	var row := Ui.row(box)
	var again := Ui.button(row, "↻ Record again", func() -> void: _close(retake), Vector2(0, 80))
	var gone := Ui.button(row, "✕ Delete", func() -> void: _close(delete), Vector2(0, 80))
	for b in [again, gone]:
		b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	Ui.button(box, "Export as WAV …", func() -> void: _close(export))


func open(slot: int, name: String, gain: float) -> void:
	_slot = slot
	_gain = gain
	_edit.text = name
	_volume.set_value_no_signal(gain)
	_show_volume(gain)
	title = "Rename " + name
	popup_centered_clamped(Vector2i(600, 420), 0.95)


func _build_volume(parent: Node) -> void:
	var row := Ui.row(parent)
	Ui.row_label(row, "Volume")
	_volume = HSlider.new()
	_volume.max_value = 2.0
	_volume.step = 0.05
	_volume.custom_minimum_size.y = Ui.CONTROL_HEIGHT
	_volume.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	row.add_child(_volume)
	_shown_volume = Ui.row_label(row, "")
	_shown_volume.custom_minimum_size.x = 80
	_volume.value_changed.connect(func(gain: float) -> void:
		_show_volume(gain)
		if _slot >= 0 and not is_equal_approx(gain, _gain):
			_gain = gain
			volume.emit(_slot, gain))


func _show_volume(gain: float) -> void:
	_shown_volume.text = "%d %%" % roundi(100.0 * gain)


func _name_it(name: String) -> void:
	if _slot >= 0 and name.strip_edges() != "":
		name_changed.emit(_slot, name.strip_edges())
	hide()


func _close(what: Signal) -> void:
	hide()
	what.emit(_slot)
