extends AcceptDialog
## Measures how late the microphone hears the headphones or the loudspeaker: plays the test tones and says what came of it.

const Ui = preload("res://ui.gd")
## So many results in a row are shown, to see whether they agree.
const SHOWN := 8
var _measure: Button
var _status: Label
var _how: Label
var _results: PackedStringArray = []

signal start_requested
signal measured(ms: float)


func setup(guitar: Node) -> void:
	title = "Sound delay"
	ok_button_text = "Close"
	var box := Ui.column(self, 18)
	Ui.dialog_label(box, "The sound comes late, over Bluetooth headphones very late. The app measures by how much, to "
		+ "put in time what you record and to tell whether you play in time.")
	_how = Ui.dialog_label(box, "")
	_measure = Ui.big(box, "Measure", Ui.PEDAL.lightened(0.1), func() -> void:
		_measure.disabled = true
		_status.text = "Measuring: keep still …"
		start_requested.emit())
	_status = Ui.dialog_label(box, "")
	_status.custom_minimum_size.y = 150
	guitar.latency_measured.connect(_on_measured)


func open(headphones: bool) -> void:
	_how.text = ("Take the headphones off and hold one earphone right at the microphone. " if headphones
		else "Turn the volume up and keep quiet. ") + "Then tap Measure: five short tones, 7 seconds."
	if not _measure.disabled:
		_status.text = ""
	popup_centered(Vector2i(640, 560))


func is_measuring() -> bool:
	return _measure.disabled


func _on_measured(ms: float, error: String) -> void:
	_measure.disabled = false
	if error != "":
		_status.text = "Not measured: " + error
	elif ms < 0.0:
		_status.text = "The tones were not heard clearly. Turn the volume up, or hold the earphone closer to the " \
			+ "microphone. Nothing was changed."
	else:
		_results.append(str(roundi(ms)))
		_results = _results.slice(-SHOWN)
		_status.text = "Delay: %d ms, saved for this output." % roundi(ms)
		if _results.size() > 1:
			_status.text += "\nMeasured so far: %s ms" % ", ".join(_results)
		measured.emit(ms)
