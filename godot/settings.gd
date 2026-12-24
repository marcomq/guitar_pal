extends RefCounted
## Versioned app settings and song metadata on disk.

const Dropouts = preload("res://dropouts.gd")
const SETTINGS_PATH := "user://settings.cfg"
## For each song its arrangement and recording order; "session" holds the one restored at start.
const ARRANGEMENTS_PATH := "user://arrangements.cfg"
const SETTINGS_VERSION := 1
const DEFAULTS := {
	"quantize": true,
	"repeats": true,
	"beats_per_bar": 4,
	"min_bpm": 80.0,
	"max_bpm": 160.0,
	"fallback": false,
	"bpm": 120.0,
	"take_minutes": 10.0,
	"monitor": false,
	"mic_source": "builtin",
	"endless": false,
	"fade_out": false,
	"pedal_record": KEY_PAGEDOWN,
	"pedal_play": KEY_PAGEUP,
	"pedal_next": KEY_RIGHT,
	"pedal_layer": KEY_LEFT,
	"buffer_frames": Dropouts.SMALLEST,
}

## `latency`: ms for each pair of output and microphone.
static func restore(settings: Dictionary, knobs: Dictionary, latency: Dictionary) -> void:
	var cfg := ConfigFile.new()
	if cfg.load(SETTINGS_PATH) != OK or cfg.get_value("app", "version", 0) != SETTINGS_VERSION:
		return
	for key in DEFAULTS:
		var v = cfg.get_value("app", key, DEFAULTS[key])
		if typeof(v) == typeof(DEFAULTS[key]) or (DEFAULTS[key] is float and v is int):
			settings[key] = v
	for key in cfg.get_section_keys("knobs") if cfg.has_section("knobs") else []:
		knobs[key] = float(cfg.get_value("knobs", key))
	var measured = cfg.get_value("audio", "latency", {})
	if measured is Dictionary:
		latency.merge(measured, true)


static func save(settings: Dictionary, knobs: Dictionary, latency: Dictionary) -> void:
	var cfg := ConfigFile.new()
	cfg.set_value("app", "version", SETTINGS_VERSION)
	for key in settings:
		cfg.set_value("app", key, settings[key])
	for knob in knobs:
		cfg.set_value("knobs", knob, knobs[knob])
	cfg.set_value("audio", "latency", latency)
	cfg.save(SETTINGS_PATH)


static func arrangements() -> ConfigFile:
	var cfg := ConfigFile.new()
	cfg.load(ARRANGEMENTS_PATH)
	return cfg
