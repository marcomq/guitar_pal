extends SceneTree
## What app_test.gd needs to use the app as a player does: fingers on the screen, a guitar into the microphone,
## ears at the output. The app is the real one, only the audio device is emulated (`GuitarNode.emulate`). Every
## control it ever shows is remembered: one that was never pressed fails the test.

const SCREEN := Vector2i(720, 1280)
const RATE := 48000
## Seconds of sound per second of test.
const SPEED := 6.0
const Exporter = preload("res://exporter.gd")
const Importer = preload("res://importer.gd")
## Containers whose buttons are made for what they list: any one of them stands for all.
const LISTS := ["_list", "_entries", "_add"]
var app: Control
var guitar: Node
var _failures := 0
## The frame the last `hear` began at.
var heard_from := 0
## Every control seen, and whether it was pressed.
var _controls := {}


## Asks for no place: the native file dialogs need a screen.
class QuietExporter extends Exporter:
	var path := ""

	func _ask_where(_name: String, write: Callable) -> void: write_to(path, write)


class QuietImporter extends Importer:
	var path := ""

	func choose() -> void: import_file(path)


## Never the player's own songs: another project name is another folder. Empties what an earlier run left there.
## `run` tells apart runs at the same time.
func own_folder(run: String) -> bool:
	var name := "guitar_pal_apptest" + run
	ProjectSettings.set_setting("application/config/name", name)
	var folder := OS.get_user_data_dir()
	if folder.get_file() != name or ProjectSettings.globalize_path("user://") != folder + "/":
		return false
	DirAccess.make_dir_recursive_absolute(folder)
	_empty(folder)
	return true


func _empty(folder: String) -> void:
	for sub in DirAccess.get_directories_at(folder):
		_empty(folder.path_join(sub))
		DirAccess.remove_absolute(folder.path_join(sub))
	for file in DirAccess.get_files_at(folder):
		DirAccess.remove_absolute(folder.path_join(file))


func open_app() -> void:
	app = preload("res://main.tscn").instantiate()
	guitar = app.get_node("Guitar")
	guitar.emulate()
	app._exporter.free()
	app._exporter = QuietExporter.new()
	app._importer.free()
	app._importer = QuietImporter.new()
	guitar.player_speed(SPEED)
	guitar.started.connect(func(_mic: String, _rate: int, _bluetooth: bool, _output: String) -> void: guitar.player_restarted())
	root.add_child(app)
	root.size = SCREEN
	await frames(3)


func close_app() -> void:
	app._notification(Node.NOTIFICATION_WM_CLOSE_REQUEST)
	app.free()
	app = null
	await frames(3)


# --- Sound ------------------------------------------------------------------------------------------------

## Plays `input` into the microphone, to its end.
func play(input: PackedFloat32Array) -> void:
	guitar.player_play(input)
	check(await until(guitar.player_done, 60.0), "the audio runs")


## What comes out over the next `seconds`, while `input` goes in.
func hear(seconds: float, input := PackedFloat32Array()) -> PackedFloat32Array:
	heard_from = guitar.player_play(input)
	var n := int(seconds * RATE)
	check(await until(func() -> bool: return guitar.player_heard() >= n, 60.0), "the audio runs")
	return guitar.player_tape().slice(0, n)


## Lets echo and reverb die away.
func fade_away() -> void:
	await hear(6.0)


static func level(sound: PackedFloat32Array, from_s := 0.0, to_s := INF) -> float:
	var sum := 0.0
	var part := sound.slice(int(from_s * RATE), mini(int(minf(to_s, 1000.0) * RATE), sound.size()))
	for s in part:
		sum += s * s
	return sqrt(sum / maxi(part.size(), 1))


## 1: the same sound, 0: nothing in common.
static func likeness(a: PackedFloat32Array, b: PackedFloat32Array) -> float:
	var ab := 0.0
	var aa := 1e-12
	var bb := 1e-12
	for i in mini(a.size(), b.size()):
		ab += a[i] * b[i]
		aa += a[i] * a[i]
		bb += b[i] * b[i]
	return ab / sqrt(aa * bb)


## How much of the tone of `freq` Hz is in it.
static func strength(sound: PackedFloat32Array, freq: float) -> float:
	var a := 0.0
	var b := 0.0
	for i in range(0, sound.size(), 8):
		a += sound[i] * cos(TAU * freq * i / RATE)
		b += sound[i] * sin(TAU * freq * i / RATE)
	return sqrt(a * a + b * b) / sound.size() * 8.0 + 1e-9


static func loudest(sound: PackedFloat32Array, from_s := 0.0, to_s := INF) -> int:
	var best := int(from_s * RATE)
	for i in range(best, mini(int(minf(to_s, 1000.0) * RATE), sound.size())):
		if absf(sound[i]) > absf(sound[best]):
			best = i
	return best


## One pass of strummed chords, a bar of four beats each, that joins itself without a seam.
static func strummed(chords: Array, bpm: float) -> PackedFloat32Array:
	var beat := int(60.0 / bpm * RATE)
	var out := PackedFloat32Array()
	out.resize(beat * 4 * chords.size())
	var noise := RandomNumberGenerator.new()
	noise.seed = 3
	for k in 4 * chords.size():
		var level := 0.12 if k % 4 == 0 else 0.08
		var chord: Array = chords[k / 4]
		for s in chord.size():
			_pluck(out, k * beat + s * 240, int(beat * 1.6), chord[s], level / sqrt(chord.size()), noise)
	return out


static func _pluck(out: PackedFloat32Array, at: int, ring: int, freq: float, level: float,
		noise: RandomNumberGenerator) -> void:
	var string := PackedFloat32Array()
	for _i in int(RATE / freq):
		string.append(noise.randf_range(-level, level))
	var n := string.size()
	var total := out.size()
	var i := 0
	for k in ring:
		var next := i + 1 if i + 1 < n else 0
		var damp := (ring - k) / 2400.0 if ring - k < 2400 else 1.0
		out[(at + k) % total] += string[i] * damp
		string[i] = 0.497 * (string[i] + string[next])
		i = next


static func times(pass_: PackedFloat32Array, n: float) -> PackedFloat32Array:
	var out := PackedFloat32Array()
	for _i in int(n):
		out.append_array(pass_)
	out.append_array(pass_.slice(0, int(pass_.size() * (n - int(n)))))
	return out


# --- Fingers ----------------------------------------------------------------------------------------------

func frames(n: int) -> void:
	for _i in n:
		await process_frame


## Waits until `done`, at most `seconds`; whether it came to that.
func until(done: Callable, seconds := 5.0) -> bool:
	var end := Time.get_ticks_msec() + int(seconds * 1000.0)
	while not done.call():
		if Time.get_ticks_msec() > end:
			return false
		await process_frame
	return true


func check(ok: bool, what: String) -> bool:
	if not ok:
		_failures += 1
		print("FAILED: ", what)
	return ok


## Presses `c` in its middle, for `hold_s`. `done` must come true by it, and not be true before.
func press(c: Control, what: String, done: Callable, hold_s := 0.0, wait_s := 5.0) -> bool:
	if not await _reach(c, what):
		return false
	if not check(not done.call(), what + ": already so before the press"):
		return false
	await _touch(c, Vector2(0.5, 0.5), hold_s)
	var ok := check(await until(done, wait_s), what + ": the press did nothing, or something else")
	await frames(2)
	look()
	return ok


## Puts the finger on `slider` where `value` is.
func slide(slider: Slider, what: String, value: float) -> void:
	if not await _reach(slider, what):
		return
	var part := (value - slider.min_value) / (slider.max_value - slider.min_value)
	var knob := slider.get_theme_icon("grabber").get_size()
	var at := Vector2(0.5, 0.5)
	if slider is VSlider:
		at.y = 1.0 - (part * (slider.size.y - knob.y) + knob.y / 2.0) / slider.size.y
	else:
		at.x = (part * (slider.size.x - knob.x) + knob.x / 2.0) / slider.size.x
	await _touch(slider, at, 0.0)
	var near := 0.03 * (slider.max_value - slider.min_value)
	check(absf(slider.value - value) <= near, "%s: moved to %s, not %s" % [what, slider.value, value])


## Types `text` over what is in `edit`, and Enter.
func type(edit: LineEdit, what: String, text: String, enter := true) -> void:
	var control: Control = edit.get_parent() if edit.get_parent() is SpinBox else edit
	if not await _reach(control, what):
		return
	await _touch(edit, Vector2(0.3, 0.5), 0.0)
	edit.select_all()
	for letter in text:
		await key(OS.find_keycode_from_string(letter.to_upper()), letter.unicode_at(0))
	if enter:
		await key(KEY_ENTER)
	await frames(2)
	look()


func key(code: Key, letter := 0) -> void:
	for down in [true, false]:
		var event := InputEventKey.new()
		event.keycode = code
		event.unicode = letter if down else 0
		event.pressed = down
		root.push_input(event, true)
		await process_frame


## Scrolls to `c` as the player would; whether a finger can get at it.
func _reach(c: Control, what: String) -> bool:
	look()
	var shown := func() -> bool: return c.is_visible_in_tree() and c.get_window().visible
	if not check(c != null and await until(shown, 1.0), what + ": not on screen"):
		return false
	_controls[id_of(c)] = true
	var above := c.get_parent()
	while above != null:
		if above is ScrollContainer:
			above.ensure_control_visible(c)
		above = above.get_parent()
	await frames(2)
	if not check(Rect2(Vector2.ZERO, SCREEN).has_point(_place(c, Vector2(0.5, 0.5))), what + ": off the screen"):
		return false
	return check(not (c is BaseButton and c.disabled), what + ": disabled")


func _place(c: Control, at: Vector2) -> Vector2:
	var place := c.get_global_transform_with_canvas() * (c.size * at)
	var window := c.get_window()
	return place if window == root else Vector2(window.position) + place


func _touch(c: Control, at: Vector2, hold_s: float) -> void:
	var place := _place(c, at)
	var move := InputEventMouseMotion.new()
	move.position = place
	move.global_position = place
	root.push_input(move, true)
	await process_frame
	for down in [true, false]:
		var event := InputEventMouseButton.new()
		event.button_index = MOUSE_BUTTON_LEFT
		event.button_mask = MOUSE_BUTTON_MASK_LEFT if down else 0
		event.pressed = down
		event.position = place
		event.global_position = place
		root.push_input(event, true)
		if down and hold_s > 0.0:
			await create_timer(hold_s).timeout
		await process_frame


# --- Every control ----------------------------------------------------------------------------------------

## The button with `text` below `parent`; the first when there are several, `null` for none.
func button(parent: Node, text: String) -> Button:
	for b in parent.find_children("*", "Button", true, false):
		if b.text == text and not b.is_queued_for_deletion():
			return b
	return null


## Remembers every control there is, shown or not.
func look() -> void:
	if app != null:
		_look(app)


func _look(node: Node) -> void:
	for child in node.get_children(true):
		if child is PopupMenu or child is ScrollBar or child.is_queued_for_deletion():
			continue
		if child is BaseButton or child is Slider or child is SpinBox or child is LineEdit:
			var id := id_of(child)
			_controls[id] = _controls.get(id, false)
		if not child is SpinBox and not child is LineEdit:
			_look(child)


## Where a control belongs, and the name the code has for it; else its text, without what changes.
func id_of(c: Control) -> String:
	var owner_ := c.get_parent()
	var list := ""
	while owner_.get_script() == null:
		owner_ = owner_.get_parent()
	var name := ""
	for property in owner_.get_property_list():
		if not property.usage & PROPERTY_USAGE_SCRIPT_VARIABLE:
			continue
		var value = owner_.get(property.name)
		if value is Object and is_instance_valid(value) and value == c:
			name = property.name
		elif value is Dictionary and value.find_key(c) != null:
			name = "%s.%s" % [property.name, value.find_key(c)]
		elif value is Array and c in value:
			name = property.name
		elif property.name in LISTS and value is Node and value.is_ancestor_of(c):
			var row := c.get_parent()
			list = property.name + ("" if row == value else "/%d" % c.get_index())
	if name == "":
		name = list
	if name == "":
		name = c.prefix if c is SpinBox else c.get("text")
		name = name.rstrip(" ▸▾")
		for digit in "0123456789":
			name = name.replace(digit, "#")
		while "##" in name:
			name = name.replace("##", "#")
	return owner_.get_script().resource_path.get_file().get_basename() + ": " + name


## "main: OK" is the question's button before its first question: it always gets a text of its own.
func never_pressed() -> PackedStringArray:
	return PackedStringArray(_controls.keys().filter(func(id: String) -> bool:
		return not _controls[id] and id != "main: OK"))


func how_many() -> int:
	return _controls.size()
