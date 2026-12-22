extends AcceptDialog
## The saved songs: save the loops under a name, open one, delete one, or write the song on screen as a WAV file.

const Ui = preload("res://ui.gd")
var _list: VBoxContainer
var _edit: LineEdit
var _export: Button

signal save_requested(name: String)
signal open_requested(name: String)
signal delete_requested(name: String)
signal export_requested
signal import_requested


func _init() -> void:
	title = "Songs"
	ok_button_text = "Close"
	var box := Ui.column(self, 14)
	var row := Ui.row(box)
	_edit = LineEdit.new()
	_edit.placeholder_text = "Song name"
	_edit.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_edit.text_submitted.connect(_save)
	row.add_child(_edit)
	Ui.button(row, "Save", func() -> void: _save(_edit.text), Vector2(0, 72))
	_export = Ui.button(box, "Export song as WAV …", func() -> void:
		hide()
		export_requested.emit())
	Ui.button(box, "Import a song (WAV, MP3) …", func() -> void:
		hide()
		import_requested.emit())
	Ui.dialog_label(box, "Open:")
	var scroll := ScrollContainer.new()
	scroll.custom_minimum_size = Vector2(0, 430)
	box.add_child(scroll)
	_list = Ui.column(scroll, 10)
	_list.size_flags_horizontal = Control.SIZE_EXPAND_FILL


## `current` is the name of the song on screen, `empty` whether it has no parts.
func open(current: String, empty: bool, names: PackedStringArray) -> void:
	_export.disabled = empty
	_edit.text = current
	for c in _list.get_children():
		c.queue_free()
	for name in names:
		var row := Ui.row(_list)
		var song := Ui.button(row, name, func() -> void:
			hide()
			open_requested.emit(name))
		song.size_flags_horizontal = Control.SIZE_EXPAND_FILL
		song.clip_text = true
		Ui.button(row, "✕", func() -> void:
			hide()
			delete_requested.emit(name), Vector2(72, 72)).tooltip_text = "Delete"
	if names.is_empty():
		Ui.label(_list, "No songs saved yet.")
	popup_centered(Vector2i(640, 820))


func _save(name: String) -> void:
	name = name.strip_edges()
	if name != "":
		hide()
		save_requested.emit(name)
