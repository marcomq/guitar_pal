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
		error = _store("songs", name, _song)
	return error


## Arranges a song whose loops were just written: `parts` as slot, times, slot, times, ...; the error or "".
## Without its arrangement the song is incomplete: then its loops go again.
func add_song(name: String, parts: PackedInt32Array) -> String:
	var song := Song.new()
	song.name = name
	for i in range(0, parts.size(), 2):
		song.add(parts[i])
		song.arranged.append([parts[i], parts[i + 1]])
	var error := _store("songs", name, song)
	if error != "":
		var folder := songs_dir().path_join(name)
		for file in DirAccess.get_files_at(folder):
			DirAccess.remove_absolute(folder.path_join(file))
		DirAccess.remove_absolute(folder)
	return error


## Replaces the loops with the song `name`; the error or "".
func open_song(name: String) -> String:
	var data: Dictionary = Settings.arrangements().get_value("songs", name, {})
	var error: String = _guitar.load_song(songs_dir(), name)
	if error == "":
		_song.begin_loading(data, name, Array(_guitar.song_slots(songs_dir(), name)))
	return error


## Deletes the song `name` from disk; the error or "". Its loops stay on screen when it is open, without a name.
func delete_song(name: String) -> String:
	var error: String = _guitar.delete_song(songs_dir(), name)
	if error != "":
		return error
	if _song.name == name:
		_song.name = ""
	var cfg := Settings.arrangements()
	if cfg.has_section_key("songs", name):
		cfg.erase_section_key("songs", name)
		var saved := cfg.save(Settings.ARRANGEMENTS_PATH)
		if saved != OK:
			return "the song was deleted, but its arrangement can't be removed: " + error_string(saved)
	return ""


## When saving fails, the session saved before stays the one to restore.
## `false` when the loops could not be written.
func save_session() -> bool:
	if _song.order.is_empty():
		_mark_session(false)
	elif _guitar.save_song(session_dir(), SESSION) == "":
		_mark_session(true)
		_store("session", SESSION, _song)
	else:
		return false
	return true


## Brings the loops back as the app was left; `false` when there are none, or the session is broken.
func restore_session() -> bool:
	var cfg := Settings.arrangements()
	# Unknown, e.g. when the file can't be read: then the folders decide.
	if not cfg.get_value("session", "kept", true):
		return false
	for name in [SESSION, LEGACY_SESSION]:
		if _guitar.load_song(session_dir(), name) == "":
			var data: Dictionary = cfg.get_value("session", name, {})
			_song.begin_loading(data, data.get("name", ""), Array(_guitar.song_slots(session_dir(), name)))
			return true
	return false


func _mark_session(kept: bool) -> void:
	var cfg := Settings.arrangements()
	cfg.set_value("session", "kept", kept)
	cfg.save(Settings.ARRANGEMENTS_PATH)


## The error or "".
func _store(section: String, name: String, song: Song) -> String:
	var cfg := Settings.arrangements()
	cfg.set_value(section, name, song.to_data())
	var error := cfg.save(Settings.ARRANGEMENTS_PATH)
	return "the arrangement can't be written: " + error_string(error) if error != OK else ""
