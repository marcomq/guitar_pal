extends VBoxContainer
## An imported song to play along with: tap a section to go there, repeat one, the song's volume. Hidden while no
## song is open.

const Ui = preload("res://ui.gd")
const Parts = preload("res://parts.gd")
var song_name := ""
var _guitar: Node
var _song := {}
var _title: Label
var _sections: HBoxContainer
var _play: Button
var _repeat: Button
var _repeating := false
## The section last scrolled into view.
var _shown := -1
var _volume: HSlider

## The song starts to play.
signal started


func setup(guitar: Node) -> void:
	_guitar = guitar
	add_theme_constant_override("separation", 10)
	var head := Ui.row(self)
	_title = Ui.label(head, "", 22)
	_title.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_title.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	Ui.button(head, "✕", close, Vector2(76, 60))
	var strip := ScrollContainer.new()
	strip.vertical_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	strip.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_SHOW_NEVER
	add_child(strip)
	_sections = HBoxContainer.new()
	strip.add_child(_sections)
	var row := Ui.row(self)
	_play = Ui.button(row, "", _play_or_stop, Vector2(130, 68))
	_repeat = Ui.button(row, "⟳ Repeat", func() -> void: _set_repeat(not _repeating), Vector2(150, 68))
	Ui.row_label(row, "Volume")
	_volume = HSlider.new()
	_volume.max_value = 1.0
	_volume.step = 0.05
	_volume.value = 0.8
	_volume.custom_minimum_size.y = 56
	_volume.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	_volume.size_flags_vertical = Control.SIZE_SHRINK_CENTER
	_volume.value_changed.connect(func(v: float) -> void: _guitar.backing_volume(v))
	row.add_child(_volume)
	hide()


## Shows the song that was loaded into the player; `song` as in `GuitarNode.imported`.
func open(name: String, song: Dictionary) -> void:
	song_name = name
	_song = song
	for c in _sections.get_children():
		_sections.remove_child(c)
		c.queue_free()
	for k in song.sections.size():
		var b := Ui.button(_sections, song.sections[k].name, func() -> void: _go_to(k), Vector2(0, 68))
		b.add_theme_font_size_override("font_size", 22)
	_guitar.backing_volume(_volume.value)
	_set_repeat(false)
	show()


func close() -> void:
	song_name = ""
	_guitar.import_close()
	hide()


func is_playing() -> bool:
	return visible and _guitar.backing_state().playing


func stop() -> void:
	if visible:
		_guitar.backing_stop()


func _go_to(section: int) -> void:
	_guitar.backing_play(section)
	started.emit()


func _play_or_stop() -> void:
	if is_playing():
		stop()
	else:
		_go_to(-1)


func _set_repeat(on: bool) -> void:
	_repeating = on
	_guitar.backing_repeat(on)
	Ui.paint(_repeat, Ui.GOLD.darkened(0.5) if on else Ui.PEDAL.darkened(0.35))


func _process(_delta: float) -> void:
	if not visible:
		return
	var state: Dictionary = _guitar.backing_state()
	_title.text = "♫ %s   %s / %s" % [song_name, Ui.clock(state.seconds), Ui.clock(_song.seconds)]
	_play.text = "■ Stop" if state.playing else "▶ Play"
	if state.section != _shown:
		_shown = state.section
		if _shown >= 0:
			_sections.get_parent().ensure_control_visible(_sections.get_child(_shown))
	var names := []
	for k in _sections.get_child_count():
		var name: String = _song.sections[k].name
		if not name in names:
			names.append(name)
		var color: Color = Parts.SLOT_COLORS[names.find(name) % Parts.SLOT_COLORS.size()]
		var shade := color.darkened(0.6)
		if k == state.section:
			shade = color.darkened(0.15)
		elif k == state.next and Time.get_ticks_msec() % 500 < 250:
			shade = color.darkened(0.3)
		Ui.paint(_sections.get_child(k), shade, color)
