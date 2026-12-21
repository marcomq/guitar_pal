extends RefCounted
## Songs on disk, and the session: the loops as the app was left. The engine writes the loops, the arrangement
## goes into arrangements.cfg.

const Settings = preload("res://settings.gd")
const Song = preload("res://song.gd")
## The loops as the app was left: restored at the next start.
const SESSION := "Last session"
## The name sessions were saved under before 2026-12-20.
const LEGACY_SESSION := "Zuletzt"
var _guitar: Node
var _song: Song


func _init(guitar: Node, song: Song) -> void:
	_guitar = guitar
	_song = song


func names() -> PackedStringArray:
	return _guitar.songs(songs_dir())


static func songs_dir() -> String:
	return OS.get_user_data_dir().path_join("songs")


static func session_dir() -> String:
	return OS.get_user_data_dir().path_join("session")


## Saves the loops as the song `name`; the error or "".
func save_song(name: String) -> String:
	var error: String = _guitar.save_song(songs_dir(), name)
	if error == "":
		_song.name = name
		_store("songs", name, _song)
	return error


## Arranges a song whose loops are on disk already: `parts` as slot, times, slot, times, ...
func add_song(name: String, parts: PackedInt32Array) -> void:
	var song := Song.new()
	song.name = name
	for i in range(0, parts.size(), 2):
		song.add(parts[i])
		song.arranged.append([parts[i], parts[i + 1]])
	_store("songs", name, song)


## Replaces the loops with the song `name`; the error or "".
func open_song(name: String) -> String:
	var data: Dictionary = Settings.arrangements().get_value("songs", name, {})
	var error: String = _guitar.load_song(songs_dir(), name)
	if error == "":
		_song.begin_loading(data, name)
	return error


func save_session() -> void:
	var kept: bool = not _song.order.is_empty() and _guitar.save_song(session_dir(), SESSION) == ""
	_mark_session(kept)
	if kept:
		_store("session", SESSION, _song)


## Brings the loops back as the app was left; `false` when there are none, or the session is broken.
func restore_session() -> bool:
	var cfg := Settings.arrangements()
	if not cfg.get_value("session", "kept", false):
		return false
	for name in [SESSION, LEGACY_SESSION]:
		if _guitar.load_song(session_dir(), name) == "":
			var data: Dictionary = cfg.get_value("session", name, {})
			_song.begin_loading(data, data.get("name", ""))
			return true
	_mark_session(false)
	return false


func _mark_session(kept: bool) -> void:
	var cfg := Settings.arrangements()
	cfg.set_value("session", "kept", kept)
	cfg.save(Settings.ARRANGEMENTS_PATH)


func _store(section: String, name: String, song: Song) -> void:
	var cfg := Settings.arrangements()
	cfg.set_value(section, name, song.to_data())
	cfg.save(Settings.ARRANGEMENTS_PATH)
