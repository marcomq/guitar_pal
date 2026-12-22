extends AcceptDialog
## The order of the song: how often each part comes, and what comes after what.

const Ui = preload("res://ui.gd")
const Parts = preload("res://parts.gd")
const Song = preload("res://song.gd")
var _song: Song
## Slot → the name of its part.
var _name_of: Callable
var _entries: HFlowContainer
var _add: HFlowContainer
var _endless: CheckButton
var _held_since := 0.0

signal changed
signal endless_toggled(on: bool)


func setup(song: Song, name_of: Callable) -> void:
	_song = song
	_name_of = name_of
	title = "Song order"
	ok_button_text = "Done"
	var box := Ui.column(self, 14)
	Ui.dialog_label(box, "Tap: more often (×1 … ×4).  Hold: remove.", 20)
	_entries = HFlowContainer.new()
	box.add_child(_entries)
	Ui.dialog_label(box, "Add:", 20)
	_add = HFlowContainer.new()
	box.add_child(_add)
	Ui.button(box, "As recorded", func() -> void:
		_song.arranged.clear()
		_refresh())
	_endless = CheckButton.new()
	_endless.text = "Endless (intro only the first time)"
	_endless.custom_minimum_size.y = Ui.CONTROL_HEIGHT
	_endless.toggled.connect(func(on: bool) -> void: endless_toggled.emit(on))
	box.add_child(_endless)
	confirmed.connect(func() -> void: changed.emit())


func open(endless: bool) -> void:
	_endless.set_pressed_no_signal(endless)
	_refresh()
	popup_centered(Vector2i(640, 700))


func _refresh() -> void:
	for c in _entries.get_children() + _add.get_children():
		c.queue_free()
	var entries := _song.entries()
	for k in entries.size():
		var entry: Array = entries[k]
		var b := Button.new()
		b.text = "%s ×%d" % [_name_of.call(entry[0]), entry[1]]
		b.custom_minimum_size = Vector2(0, 70)
		Ui.paint(b, Parts.SLOT_COLORS[entry[0]].darkened(0.4))
		b.button_down.connect(func() -> void: _held_since = Time.get_ticks_msec() / 1000.0)
		b.button_up.connect(func() -> void: _on_entry_released(k))
		_entries.add_child(b)
	for s in _song.order:
		Ui.button(_add, "+ " + _name_of.call(s), func() -> void:
			_song.arranged = _song.entries()
			_song.arranged.append([s, 1])
			_refresh(), Vector2(0, 70))
	changed.emit()


## A tap repeats the `k`th entry of the song once more (after ×4 comes ×1); a hold removes it.
func _on_entry_released(k: int) -> void:
	_song.arranged = _song.entries()
	if Time.get_ticks_msec() / 1000.0 - _held_since >= Ui.HOLD_S:
		_song.arranged.remove_at(k)
	else:
		var entry: Array = _song.arranged[k]
		_song.arranged[k] = [entry[0], entry[1] % 4 + 1]
	_refresh()
