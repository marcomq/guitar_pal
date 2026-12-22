extends RefCounted
## The look of the app: its colours, and the rows, buttons and labels every screen is built from.

const PEDAL := Color(0.08, 0.42, 0.36)
const ALARM := Color(0.85, 0.15, 0.1)
const GOLD := Color(0.95, 0.75, 0.3)
const CREAM := Color(0.95, 0.93, 0.85)
const CONTROL_HEIGHT := 76
## A press this long is a hold.
const HOLD_S := 0.6


static func row(parent: Node, separation := 12) -> HBoxContainer:
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", separation)
	parent.add_child(row)
	return row


static func column(parent: Node, separation: int) -> VBoxContainer:
	var column := VBoxContainer.new()
	column.add_theme_constant_override("separation", separation)
	parent.add_child(column)
	return column


## A button in the theme's own look.
static func button(parent: Node, text: String, on_press: Callable, min_size := Vector2(0, CONTROL_HEIGHT)) -> Button:
	var b := Button.new()
	b.text = text
	b.custom_minimum_size = min_size
	b.pressed.connect(on_press)
	parent.add_child(b)
	return b


## A big, plainly coloured button.
static func big(parent: Node, text: String, color: Color, on_press: Callable) -> Button:
	var b := Button.new()
	b.text = text
	b.custom_minimum_size = Vector2(0, 110)
	b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	paint(b, color)
	b.pressed.connect(on_press)
	parent.add_child(b)
	return b


static func paint(b: Button, color: Color, border := Color(0, 0, 0, 0.5)) -> void:
	var style := box(color, 18, border, 3, 10)
	for state in ["normal", "hover", "pressed", "focus"]:
		b.add_theme_stylebox_override(state, style)
	b.add_theme_stylebox_override("disabled", box(color.darkened(0.6), 18, border, 3, 10))
	for state in ["font_color", "font_hover_color", "font_pressed_color", "font_focus_color"]:
		b.add_theme_color_override(state, CREAM)
	b.add_theme_color_override("font_disabled_color", Color(CREAM, 0.35))


static func box(bg: Color, radius: int, border: Color, border_w: int, pad: int, thickness := 0) -> StyleBoxFlat:
	var b := StyleBoxFlat.new()
	b.bg_color = bg
	b.set_corner_radius_all(radius)
	b.border_color = border
	b.set_border_width_all(border_w)
	b.set_content_margin_all(pad)
	if thickness > 0:
		b.content_margin_left = thickness
		b.content_margin_right = thickness
	return b


static func label(parent: Node, text: String, size := 0) -> Label:
	var l := Label.new()
	l.text = text
	style_label(l)
	if size > 0:
		l.add_theme_font_size_override("font_size", size)
	parent.add_child(l)
	return l


## A label right in a dialog. Without a width, its wrapped text counts as one letter wide when the dialog first
## opens, which makes the dialog taller than the screen.
static func dialog_label(parent: Node, text: String, size := 0) -> Label:
	var l := label(parent, text, size)
	l.custom_minimum_size.x = 560
	return l


static func style_label(l: Label) -> void:
	l.add_theme_color_override("font_shadow_color", Color(0, 0, 0, 0.7))
	l.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART


static func row_label(parent: Node, text: String) -> Label:
	var l := label(parent, text)
	l.autowrap_mode = TextServer.AUTOWRAP_OFF
	return l


## 75.3 → "1:15"
static func clock(seconds: float) -> String:
	return "%d:%02d" % [int(seconds) / 60, int(seconds) % 60]
