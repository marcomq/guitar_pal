extends AcceptDialog
## The saved songs: save the loops under a name, open one, or write the song on screen as a WAV file. Below them
## the imported songs to play along with.

const Ui = preload("res://ui.gd")
var _list: VBoxContainer
var _edit: LineEdit
var _export: Button

signal save_requested(name: String)
signal open_requested(name: String)
signal export_requested
signal import_requested
## Open an imported song.
signal play_along_requested(name: String)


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
	Ui.label(box, "Open:")
	var scroll := ScrollContainer.new()
	scroll.custom_minimum_size = Vector2(0, 430)
	box.add_child(scroll)
	_list = Ui.column(scroll, 10)
	_list.size_flags_horizontal = Control.SIZE_EXPAND_FILL


## `current` is the name of the song on screen, `empty` whether it has no parts; `imported` are the songs to play
## along with.
func open(current: String, empty: bool, names: PackedStringArray, imported: PackedStringArray) -> void:
	_export.disabled = empty
	_edit.text = current
	for c in _list.get_children():
		c.queue_free()
	_add_buttons(names, "", open_requested)
	if names.is_empty():
		Ui.label(_list, "No songs saved yet.")
	if not imported.is_empty():
		Ui.label(_list, "Play along:")
		_add_buttons(imported, "♫ ", play_along_requested)
	popup_centered(Vector2i(640, 820))


func _add_buttons(names: PackedStringArray, mark: String, chosen: Signal) -> void:
	for name in names:
		Ui.button(_list, mark + name, func() -> void:
			hide()
			chosen.emit(name))


func _save(name: String) -> void:
	name = name.strip_edges()
	if name != "":
		hide()
		save_requested.emit(name)
