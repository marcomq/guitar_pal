extends ConfirmationDialog
## What was found in a song before it is imported: its sections, to listen to, rename or join. Then the choice:
## the whole song as a single loop, or a loop for every different part.

const Ui = preload("res://ui.gd")
const Parts = preload("res://parts.gd")
const NAMES := ["Intro", "Verse", "Chorus", "Bridge", "Solo", "Outro"]
## Entries of the menu after the names.
const ALIKE := 100
const JOIN := 101
var _guitar: Node
var _song := {}
var _edit: LineEdit
var _found: Label
var _list: VBoxContainer
var _parts_button: Button
var _problem: Label
var _menu := PopupMenu.new()
## The section the menu is open for.
var _at := -1

signal one_song(name: String)
signal as_parts(name: String)
signal given_up
signal listening


func setup(guitar: Node) -> void:
	_guitar = guitar
	title = "Import song"
	ok_button_text = "As one song"
	_parts_button = add_button("As parts", true, "parts")
	# Three buttons in a row have to fit a phone.
	add_theme_constant_override("buttons_min_width", 180)
	var box := Ui.column(self, 12)
	_edit = LineEdit.new()
	_edit.placeholder_text = "Song name"
	box.add_child(_edit)
	_found = Ui.dialog_label(box, "", 20)
	var scroll := ScrollContainer.new()
	scroll.custom_minimum_size = Vector2(0, 520)
	box.add_child(scroll)
	_list = Ui.column(scroll, 8)
	_list.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	Ui.dialog_label(box, "As one song: a single loop with everything in it. As parts: every different section becomes a loop.", 20)
	_problem = Ui.dialog_label(box, "", 20)
	_problem.add_theme_color_override("font_color", Ui.GOLD)
	_menu.hide_on_checkable_item_selection = false
	_menu.id_pressed.connect(_on_menu)
	add_child(_menu)
	confirmed.connect(func() -> void: one_song.emit(song_name()))
	custom_action.connect(func(_action: String) -> void:
		hide()
		as_parts.emit(song_name()))
	canceled.connect(func() -> void: given_up.emit())


## `song` as in `GuitarNode.imported`.
func open(name: String, song: Dictionary) -> void:
	_edit.text = name
	_song = song
	_refresh()
	popup_centered_clamped(Vector2i(640, 940), 0.95)


## Shows the sections again as they were left, with what went wrong.
func reopen(problem: String) -> void:
	_problem.text = problem
	_problem.show()
	popup_centered_clamped(Vector2i(640, 940), 0.95)


func sections() -> Array:
	return _song.sections


## The name typed in, fit for a folder.
func song_name() -> String:
	var name := _edit.text.strip_edges().validate_filename()
	return name if name != "" else "Song"


func _refresh() -> void:
	var sections: Array = _song.sections
	var length := Ui.clock(_song.seconds)
	if _song.bpm > 0.0:
		_found.text = "%s, %d BPM. The names are guesses: tap a section to change it." % [length, roundi(_song.bpm)]
	else:
		_found.text = "%s. No beat was found: it can only become a single loop." % length
	for c in _list.get_children():
		c.queue_free()
	var names := []
	for k in sections.size():
		var s: Dictionary = sections[k]
		if not s.name in names:
			names.append(s.name)
		var row := Ui.row(_list, 8)
		var color: Color = Parts.SLOT_COLORS[names.find(s.name) % Parts.SLOT_COLORS.size()]
		var bars := "%d bars" % s.bars if s.bars > 0 else ""
		var b := Ui.big(row, "%s   %s   %s" % [Ui.clock(s.start), s.name, bars], color.darkened(0.45),
			func() -> void: _open_menu(k))
		b.custom_minimum_size.y = 68
		b.alignment = HORIZONTAL_ALIGNMENT_LEFT
		Ui.button(row, "▶", func() -> void: _listen(k), Vector2(84, 68))
	var problem: String = _guitar.import_parts_problem()
	_parts_button.disabled = problem != ""
	_problem.text = "Not as parts: " + problem if problem != "" else ""
	_problem.visible = problem != ""


func _listen(k: int) -> void:
	_guitar.backing_stop()
	_guitar.backing_play(k)
	listening.emit()


func _open_menu(k: int) -> void:
	_at = k
	var alike := _alike(k).size()
	_menu.clear()
	for i in NAMES.size():
		_menu.add_item(NAMES[i], i)
	if alike > 1:
		_menu.add_separator()
		_menu.add_check_item("Rename all %d that sound like it" % alike, ALIKE)
		_menu.set_item_checked(_menu.get_item_index(ALIKE), true)
	if k + 1 < _song.sections.size():
		_menu.add_separator()
		_menu.add_item("Join with the next section", JOIN)
	_menu.popup_centered()


## The sections that sound like the `k`th, itself included.
func _alike(k: int) -> Array:
	var sections: Array = _song.sections
	return sections.filter(func(s: Dictionary) -> bool: return s.group == sections[k].group)


func _on_menu(id: int) -> void:
	var all := _menu.get_item_index(ALIKE)
	if id == ALIKE:
		_menu.set_item_checked(all, not _menu.is_item_checked(all))
		return
	if id == JOIN:
		_join(_at)
	else:
		_rename(_at, NAMES[id], all >= 0 and _menu.is_item_checked(all))
	_guitar.import_sections(_song.sections)
	_guitar.backing_load()
	_refresh()


func _rename(k: int, name: String, all: bool) -> void:
	if all:
		for s in _alike(k):
			s.name = name
		return
	# On its own now: with the others of its new name, if there are any.
	var others: Array = _song.sections.filter(func(s: Dictionary) -> bool: return s.name == name)
	var section: Dictionary = _song.sections[k]
	section.group = others[0].group if not others.is_empty() else _new_group()
	section.name = name


func _join(k: int) -> void:
	var section: Dictionary = _song.sections[k]
	var next: Dictionary = _song.sections[k + 1]
	section.end = next.end
	section.bars += next.bars
	section.group = _new_group()
	_song.sections.remove_at(k + 1)
	section.name = _own_name(k)


## The name of the `k`th section, numbered when another has it: sections of one name become one loop.
func _own_name(k: int) -> String:
	var others := []
	for i in _song.sections.size():
		if i != k:
			others.append(_song.sections[i].name)
	var name: String = _song.sections[k].name
	var base := name.rstrip("0123456789").strip_edges()
	var n := 2
	while name in others:
		name = "%s %d" % [base, n]
		n += 1
	return name


func _new_group() -> int:
	return 1 + _song.sections.map(func(s: Dictionary) -> int: return s.group).max()
