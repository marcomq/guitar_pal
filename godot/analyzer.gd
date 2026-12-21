extends RefCounted
## Smooth the microphone and output meters before driving the flower shader.

const BINS := 64
const POINTS := 128
var _spectrum := PackedFloat32Array()
var _wave := PackedFloat32Array()
var _wave_peak := 0.05
var _rms := 0.0
var _out_rms := 0.0
var _alarm := 0.0


func _init() -> void:
	_spectrum.resize(BINS)
	_wave.resize(POINTS)


func update(guitar: Node, mat: ShaderMaterial, delta: float, howling: float) -> float:
	var a: PackedFloat32Array = guitar.analyze(BINS, POINTS)
	_rms = lerpf(_rms, a[0], 1.0 - exp(-delta * 6.0))
	_out_rms = lerpf(_out_rms, a[1 + BINS + POINTS], 1.0 - exp(-delta * 6.0))
	var rise := 1.0 - exp(-delta * 14.0)
	var fall := 1.0 - exp(-delta * 2.5)
	for i in BINS:
		var v := a[1 + i]
		_spectrum[i] = lerpf(_spectrum[i], v, rise if v > _spectrum[i] else fall)
	var peak := 0.0
	for i in POINTS:
		peak = maxf(peak, absf(a[1 + BINS + i]))
	_wave_peak = maxf(lerpf(_wave_peak, peak, fall), 0.05)
	var glide := 1.0 - exp(-delta * 8.0)
	for i in POINTS:
		_wave[i] = lerpf(_wave[i], a[1 + BINS + i] / _wave_peak, glide)
	_alarm = lerpf(_alarm, howling, 1.0 - exp(-delta * (8.0 if howling > _alarm else 1.5)))

	mat.set_shader_parameter("rms", _rms)
	mat.set_shader_parameter("out_rms", _out_rms)
	mat.set_shader_parameter("spectrum", _spectrum)
	mat.set_shader_parameter("wave", _wave)
	mat.set_shader_parameter("alarm", _alarm)
	return _alarm
