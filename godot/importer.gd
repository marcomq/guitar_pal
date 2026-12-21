extends Node
## Brings a finished song into the app: asks for a WAV or MP3 file, has its sections found, shows them, and
## imports it as one song to play along with or as parts for the looper. Songs kept whole open again from here.

const Library = preload("res://library.gd")
const Exporter = preload("res://exporter.gd")
var _guitar: Node
var _library: Library
var _settings: Dictionary
var _dialog := preload("res://import_dialog.gd").new()
## The app's own copy of the file being imported: on Android the chosen place is no path the engine can open.
var _copy := ""
var _name := ""
## The name of the kept song being opened again; empty while a new one is imported.
var _reopening := ""
## The file is being read, on a thread of its own.
var _opening := false
## The sections as the player had changed them when the audio started again and the file had to be read again.
var _changed: Array = []

signal message(text: String)
## Another song is about to be opened: the one before goes.
signal opening
## A whole song is open and loaded into the player; `song` as in `GuitarNode.imported`.
signal opened(name: String, song: Dictionary)
## The parts are saved as the song `name`.
signal parts_saved(name: String)
## The preview plays a section.
signal listening


func setup(guitar: Node, library: Library, settings: Dictionary) -> void:
	_guitar = guitar
	_library = library
	_settings = settings
	_guitar.imported.connect(_on_imported)
	_dialog.setup(guitar)
	_dialog.one_song.connect(_keep_whole)
	_dialog.as_parts.connect(_save_parts)
	_dialog.given_up.connect(_give_up)
	_dialog.listening.connect(func() -> void: listening.emit())
	add_child(_dialog)


static func imports_dir() -> String:
	return OS.get_user_data_dir().path_join("imports")


func names() -> PackedStringArray:
	return _guitar.kept_imports(imports_dir())


func choose() -> void:
	if not DisplayServer.has_feature(DisplayServer.FEATURE_NATIVE_DIALOG_FILE):
		message.emit("Opening files is not possible on this device.")
		return
	DisplayServer.file_dialog_show("Import song", OS.get_system_dir(OS.SYSTEM_DIR_MUSIC), "", false,
		DisplayServer.FILE_DIALOG_MODE_OPEN_FILE, ["*.mp3,*.wav;Songs;audio/mpeg,audio/wav,audio/x-wav"],
		func(chosen: bool, paths: PackedStringArray, _filter: int) -> void:
			if chosen and not paths.is_empty():
				import_file(paths[0]))


func import_file(path: String) -> void:
	opening.emit()
	var file := path.uri_decode().get_file()
	var extension := file.get_extension().to_lower()
	_drop_copy()
	_copy = OS.get_user_data_dir().path_join("importing" + ("." + extension if extension in ["mp3", "wav"] else ""))
	var error := Exporter.copy(path, _copy)
	if error != "":
		_failed(error)
		return
	_reopening = ""
	_name = file.get_basename().validate_filename()
	_changed = []
	message.emit("Looking for verse and chorus …")
	_read()


func reopen(name: String) -> void:
	opening.emit()
	_reopening = name
	_changed = []
	_opening = true
	message.emit("Opening \"%s\" …" % name)
	_guitar.import_reopen(imports_dir(), name)


## The audio started again, maybe at another rate: what was being imported is read again.
func on_audio_restarted() -> void:
	if _dialog.visible:
		_changed = _dialog.sections()
		_name = _dialog.song_name()
		_dialog.hide()
		_read()
	elif _opening and _reopening != "":
		reopen(_reopening)
	elif _opening:
		_read()


func _read() -> void:
	_opening = true
	_guitar.import_open(_copy, _settings.beats_per_bar)


func _on_imported(song: Dictionary, error: String) -> void:
	_opening = false
	if error != "":
		_failed(error)
		return
	if not _changed.is_empty():
		song.sections = _changed
		_guitar.import_sections(_changed)
		_changed = []
	_guitar.backing_load()
	if _reopening != "":
		_ready_to_play(_reopening, song)
	else:
		message.emit("")
		_dialog.open(_name, song)


func _keep_whole(name: String, song: Dictionary) -> void:
	name = _unused(name, names())
	var error: String = _guitar.import_keep(_copy, imports_dir(), name)
	if error != "":
		_failed(error)
		return
	_drop_copy()
	_ready_to_play(name, song)


func _ready_to_play(name: String, song: Dictionary) -> void:
	message.emit("%s: tap a section to play along." % name)
	opened.emit(name, song)


func _save_parts(name: String) -> void:
	name = _unused(name, _library.names())
	var result: Dictionary = _guitar.import_as_parts(Library.songs_dir(), name)
	if result.error != "":
		_failed(result.error)
		return
	_library.add_song(name, result.song)
	_guitar.import_close()
	_drop_copy()
	parts_saved.emit(name)


func _give_up() -> void:
	_opening = false
	_guitar.import_close()
	_drop_copy()


func _failed(error: String) -> void:
	_give_up()
	message.emit("Not imported: " + error)


func _drop_copy() -> void:
	if _copy != "":
		DirAccess.remove_absolute(_copy)
	_copy = ""


## `name`, or "name 2", ... when it is taken.
static func _unused(name: String, taken: PackedStringArray) -> String:
	var lower := Array(taken).map(func(n: String) -> String: return n.to_lower())
	var free := name
	var k := 2
	while free.to_lower() in lower:
		free = "%s %d" % [name, k]
		k += 1
	return free
