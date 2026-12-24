extends Control
## A block just above the pedal, beside the flower and never over it: the song as a chain of parts, the note,
## chord and tempo with the beats of the bar, and on the right a small circle of fifths (the note sounding, the
## chord's tones) ringed by the progress of the part playing. When the pedal reaches up to the flower, only the
## wheel, note, chord and tempo are left, in the corners beside it. What is played comes from `listen`, the rest from main.gd every frame.

const FIFTHS := ["C", "G", "D", "A", "E", "B", "F♯", "D♭", "A♭", "E♭", "B♭", "F"]
const LETTERS := ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"]
const QUALITIES := {
	"": [0, 4, 7], "m": [0, 3, 7], "7": [0, 4, 7, 10], "maj7": [0, 4, 7, 11], "m7": [0, 3, 7, 10],
	"5": [0, 7], "dim": [0, 3, 6], "sus4": [0, 5, 7],
}
const CREAM := Color(0.95, 0.93, 0.85)
const IN_TUNE := Color(0.45, 0.95, 0.55)
const MARGIN := 24.0
const WHEEL_R := 64.0
## From the wheel's centre to the outside of its progress arc.
const WHEEL_OUT := WHEEL_R + 26.0
const HEIGHT := 2.0 * WHEEL_OUT + 8.0
## Where the flower sits and how far its petals reach while it is quiet, as part of the height (flower.gdshader).
const FLOWER_AT := 0.2
const FLOWER_REACH := 0.16
## From the edge of the screen when the wheel stands beside the flower.
const CORNER_MARGIN := 8.0

## The labels above and the pedal below: the block sits on the pedal, and only if it fits under the labels.
var top: Control
var pedal: Control
var tint := CREAM
var note_pc := -1
var note_text := ""
var cents := 0.0
var chord := ""
var bpm := 0.0
## 1 on a beat heard, falling to 0 until the next.
var pulse := 0.0
var loop: Dictionary = {}
## The song as [name, colour]; `song_at` the part playing, -1 for none.
var song: Array = []
var song_at := -1

var _chord_pcs: Array = []
var _chord_root := -1
var _last_note := ""


func listen(guitar: Node) -> void:
	guitar.note.connect(func(name: String, midi: int, off: float) -> void:
		note_text = name
		note_pc = midi % 12
		cents = off)
	guitar.note_off.connect(func(_midi: int) -> void:
		note_text = ""
		note_pc = -1)
	guitar.chord.connect(_set_chord)
	guitar.beat.connect(func(tempo: float) -> void:
		bpm = tempo
		pulse = 1.0)
	guitar.beat_off.connect(func() -> void: bpm = 0.0)


func _process(delta: float) -> void:
	pulse = lerpf(pulse, 0.0, 1.0 - exp(-delta * 6.0))


func _set_chord(name: String) -> void:
	chord = name
	_chord_pcs = []
	_chord_root = -1
	if name == "":
		return
	var letter := name.substr(0, 2) if name.length() > 1 and name[1] == "#" else name.substr(0, 1)
	var root := LETTERS.find(letter)
	if root < 0:
		return
	_chord_root = root
	for i in QUALITIES.get(name.substr(letter.length()), [0]):
		_chord_pcs.append((root + i) % 12)


func _draw() -> void:
	var font := ThemeDB.fallback_font
	var bottom := (pedal.get_global_rect().position.y if pedal else size.y) - 10.0
	var y := bottom - HEIGHT
	if top and y < top.get_global_rect().end.y:
		return
	if y < FLOWER_AT * size.y + FLOWER_REACH * minf(size.y, size.x * 16.0 / 9.0):
		_draw_corner(font, bottom)
		_draw_wheel(font, Vector2(size.x - CORNER_MARGIN - WHEEL_OUT, y + 4.0 + WHEEL_OUT))
		return
	var wheel := Vector2(size.x - MARGIN - WHEEL_OUT, y + 4.0 + WHEEL_OUT)
	var left := Rect2(MARGIN, y, wheel.x - WHEEL_OUT - 12.0 - MARGIN, HEIGHT)
	_draw_song(font, left)
	_draw_music(font, left)
	_draw_beats(left)
	_draw_wheel(font, wheel)


func _draw_song(font: Font, box: Rect2) -> void:
	if song.is_empty():
		return
	var fs := 28
	var sep := "  ›  "
	var total := 0.0
	for e in song:
		total += font.get_string_size(e[0], HORIZONTAL_ALIGNMENT_LEFT, -1, fs).x
	total += font.get_string_size(sep, HORIZONTAL_ALIGNMENT_LEFT, -1, fs).x * (song.size() - 1)
	if total > box.size.x:
		var scaled := maxi(14, int(fs * box.size.x / total))
		total *= float(scaled) / fs
		fs = scaled
	var x := box.position.x + maxf(0.0, (box.size.x - total) * 0.5)
	var base := box.position.y + 32.0
	for i in song.size():
		var name: String = song[i][0]
		var c: Color = song[i][1]
		var nw := font.get_string_size(name, HORIZONTAL_ALIGNMENT_LEFT, -1, fs).x
		var now := i == song_at
		_text(font, Vector2(x, base), name, fs, c.lightened(0.2) if now else Color(CREAM, 0.5))
		if now:
			draw_line(Vector2(x, base + 7.0), Vector2(x + nw, base + 7.0), Color(c, 0.35), 4.0)
			draw_line(Vector2(x, base + 7.0), Vector2(x + nw * _progress(), base + 7.0), c, 4.0)
		x += nw
		if i < song.size() - 1:
			_text(font, Vector2(x, base), sep, fs, Color(CREAM, 0.35))
			x += font.get_string_size(sep, HORIZONTAL_ALIGNMENT_LEFT, -1, fs).x


## The note big (green when in tune), the cents and the chord, each in a column of its own so
## nothing moves when a value changes or goes (the last note stays, dimmed); the tempo beside the beats.
func _draw_music(font: Font, box: Rect2) -> void:
	if note_text != "":
		_last_note = note_text
	var live := note_text != ""
	var base := box.position.y + 116.0
	var x := box.position.x
	if _last_note != "":
		var c := IN_TUNE if live and absf(cents) <= 5.0 else CREAM
		_text(font, Vector2(x, base), _last_note, 68, Color(c, 1.0 if live else 0.35))
	x += font.get_string_size("G#4", HORIZONTAL_ALIGNMENT_LEFT, -1, 68).x + 6.0
	if live:
		_text(font, Vector2(x, base), "%+d¢" % roundi(cents), 24, Color(CREAM, 0.75))
	x += font.get_string_size("-50¢", HORIZONTAL_ALIGNMENT_LEFT, -1, 24).x + 18.0
	if chord != "":
		_text(font, Vector2(x, base), chord, 48, tint.lightened(0.35))
	if bpm > 0.0:
		var t := "%d BPM" % roundi(bpm)
		var w := font.get_string_size(t, HORIZONTAL_ALIGNMENT_LEFT, -1, 24).x
		_text(font, Vector2(box.end.x - w, box.position.y + 160.0), t, 24, Color(CREAM, 0.75))


## Tempo, chord and note above one another, left of the flower.
func _draw_corner(font: Font, bottom: float) -> void:
	if note_text != "":
		_last_note = note_text
	var live := note_text != ""
	var c := IN_TUNE if live and absf(cents) <= 5.0 else CREAM
	_text(font, Vector2(MARGIN, bottom - 12.0), _last_note, 48, Color(c, 1.0 if live else 0.35))
	_text(font, Vector2(MARGIN, bottom - 68.0), chord, 36, tint.lightened(0.35))
	if bpm > 0.0:
		_text(font, Vector2(MARGIN, bottom - 116.0), "%d BPM" % roundi(bpm), 24, Color(CREAM, 0.75))


## A dot per beat of the bar; the one sounding now swells and fades with it.
func _draw_beats(box: Rect2) -> void:
	var per_bar: int = loop.get("beats_per_bar", 0)
	if not loop.get("running", false) or per_bar <= 0:
		return
	var beat: int = loop.get("beat", 0)
	var phase: float = loop.get("beat_phase", 0.0)
	var step := 30.0
	var x0 := box.get_center().x - step * (per_bar - 1) * 0.5
	var cy := box.position.y + 152.0
	for i in per_bar:
		var p := Vector2(x0 + step * i, cy)
		if i == beat:
			draw_circle(p, 10.0 + 4.0 * (1.0 - phase), tint.lightened(0.3))
		else:
			draw_circle(p, 7.0, Color(CREAM, 0.6 if i < beat else 0.2))


## The circle of fifths, C at the top, on a dark disc; around it the part's progress with a tick per bar line,
## in the middle which bar it is in.
func _draw_wheel(font: Font, c: Vector2) -> void:
	draw_circle(c, WHEEL_R + 18.0, Color(0, 0, 0, 0.45))
	var bars: int = loop.get("bars", 0)
	if loop.get("playing", -1) >= 0 and bars > 0:
		var start := -PI * 0.5
		var arc_r := WHEEL_OUT - 4.0
		draw_arc(c, arc_r, 0.0, TAU, 64, Color(tint, 0.25), 6.0, true)
		draw_arc(c, arc_r, start, start + TAU * _progress(), 64, tint.lightened(0.2), 6.0, true)
		for b in bars:
			var d := Vector2.from_angle(start + TAU * b / bars)
			draw_line(c + d * (arc_r - 6.0), c + d * (arc_r + 6.0), Color(CREAM, 0.6), 2.0)
		var label := "%d/%d" % [loop.get("bar", 0) + 1, bars]
		_centered(font, c, label, 20, Color(CREAM, 0.8))

	for i in 12:
		var pc := (i * 7) % 12
		var p := c + Vector2.from_angle(-PI * 0.5 + TAU * i / 12.0) * WHEEL_R
		var col := Color(CREAM, 0.45)
		if pc in _chord_pcs:
			draw_circle(p, 15.0, tint.darkened(0.1) if pc == _chord_root else Color(0, 0, 0, 0.6))
			draw_arc(p, 15.0, 0.0, TAU, 24, tint.lightened(0.4), 2.0, true)
			col = CREAM
		if pc == note_pc:
			draw_circle(p, 17.0, CREAM)
			draw_arc(p, 17.0, 0.0, TAU, 24, IN_TUNE if absf(cents) <= 5.0 else tint, 3.0, true)
			col = Color(0.08, 0.08, 0.08)
		_centered(font, p, FIFTHS[i], 20, col)


## How far the part playing has got: 0 at its first beat .. 1 at its end.
func _progress() -> float:
	var bars: int = loop.get("bars", 0)
	var per_bar: int = loop.get("beats_per_bar", 0)
	if bars <= 0 or per_bar <= 0:
		return 0.0
	var beats: float = loop.get("beat", 0) + loop.get("beat_phase", 0.0)
	return clampf((loop.get("bar", 0) + beats / per_bar) / bars, 0.0, 1.0)


func _centered(font: Font, at: Vector2, text: String, fs: int, c: Color) -> void:
	var ts := font.get_string_size(text, HORIZONTAL_ALIGNMENT_LEFT, -1, fs)
	draw_string(font, at + Vector2(-ts.x * 0.5, font.get_ascent(fs) * 0.5 - 2.0), text,
		HORIZONTAL_ALIGNMENT_LEFT, -1, fs, c)


func _text(font: Font, at: Vector2, text: String, fs: int, c: Color) -> void:
	draw_string_outline(font, at, text, HORIZONTAL_ALIGNMENT_LEFT, -1, fs, 6, Color(0, 0, 0, 0.75))
	draw_string(font, at, text, HORIZONTAL_ALIGNMENT_LEFT, -1, fs, c)
