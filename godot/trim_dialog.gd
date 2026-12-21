extends ConfirmationDialog
## Which bars of a take the loop keeps. Made for one use: it frees itself when it is closed.

const Ui = preload("res://ui.gd")


## The part in `slot` has `bars` bars from bar `start` of the `available` ones; `grid`: recorded by count-in.
func setup(guitar: Node, slot: int, name: String, start: int, bars: int, available: int, suggested: int,
		grid: bool) -> void:
	title = "Trim " + name
	ok_button_text = "Apply and play"
	var box := VBoxContainer.new()
	add_child(box)
	var first := SpinBox.new()
	first.prefix = "First bar"
	first.min_value = 1
	first.max_value = available
	first.value = mini(start + 1, available)
	box.add_child(first)
	var last := SpinBox.new()
	last.prefix = "Last bar"
	last.min_value = 1
	last.max_value = available
	last.value = mini(start + bars, available)
	box.add_child(last)
	first.value_changed.connect(func(value: float) -> void:
		if value > last.value:
			last.value = value)
	last.value_changed.connect(func(value: float) -> void:
		if value < first.value:
			first.value = value)
	Ui.big(box, "Use suggested %d bars" % suggested, Ui.PEDAL.darkened(0.35), func() -> void:
		if grid:
			guitar.trim_take(slot, 0, suggested)
		else:
			guitar.take_length(suggested)
		queue_free())
	confirmed.connect(func() -> void:
		guitar.trim_take(slot, int(first.value) - 1, int(last.value))
		queue_free())
	canceled.connect(queue_free)
