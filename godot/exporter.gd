extends Node
## Writes a part or the song as a WAV file where the player wants it: asks for the place, lets the engine write
## the file into the app's own folder, then copies it there (on Android the place is no path the engine can open).

const COPY_BYTES := 1 << 20
var _guitar: Node
## Where the file being written goes; empty when none is.
var _target := ""

signal message(text: String)


func setup(guitar: Node) -> void:
	_guitar = guitar
	_guitar.exported.connect(_on_exported)


func export_part(slot: int, name: String) -> void:
	_ask_where(name, func(path: String) -> void: _guitar.export_part(slot, path))


## `parts` as slot, times, slot, times, ...
func export_song(parts: PackedInt32Array, name: String) -> void:
	_ask_where(name if name != "" else "Song", func(path: String) -> void: _guitar.export_song(parts, path))


func _ask_where(name: String, write: Callable) -> void:
	if _target != "":
		message.emit("Another file is still being written.")
		return
	if not DisplayServer.has_feature(DisplayServer.FEATURE_NATIVE_DIALOG_FILE):
		message.emit("Saving files is not possible on this device.")
		return
	var folder := OS.get_system_dir(OS.SYSTEM_DIR_MUSIC)
	DisplayServer.file_dialog_show("Export as WAV", folder, name.validate_filename() + ".wav", false,
		DisplayServer.FILE_DIALOG_MODE_SAVE_FILE, ["*.wav;WAV audio;audio/wav"],
		func(chosen: bool, paths: PackedStringArray, _filter: int) -> void:
			if chosen and not paths.is_empty():
				write_to(paths[0], write))


func write_to(target: String, write: Callable) -> void:
	_target = target
	message.emit("Writing the WAV file …")
	write.call(_rendered())


func _on_exported(error: String) -> void:
	if error == "":
		error = copy(_rendered(), _target)
	DirAccess.remove_absolute(_rendered())
	message.emit("Exported: " + _target.uri_decode().get_file() if error == "" else "Not exported: " + error)
	_target = ""


static func _rendered() -> String:
	return OS.get_user_data_dir().path_join("export.wav")


## Copies a file, also to or from a place Android's file dialog gave; the error or "". A file it replaces stays
## until the copy is complete, except on Android: what its dialog gave can't be renamed.
static func copy(from: String, to: String) -> String:
	if to.begins_with("content://") or not FileAccess.file_exists(to):
		return _write(from, to)
	var part := to + ".saving"
	var n := 1
	while FileAccess.file_exists(part) or DirAccess.dir_exists_absolute(part):
		n += 1
		part = "%s.saving%d" % [to, n]
	var error := _write(from, part)
	if error == "":
		var renamed := DirAccess.rename_absolute(part, to)
		error = error_string(renamed) if renamed != OK else ""
	if error != "":
		DirAccess.remove_absolute(part)
	return error


static func _write(from: String, to: String) -> String:
	var source := FileAccess.open(from, FileAccess.READ)
	if source == null:
		return error_string(FileAccess.get_open_error())
	var target := FileAccess.open(to, FileAccess.WRITE)
	if target == null:
		return error_string(FileAccess.get_open_error())
	while source.get_position() < source.get_length():
		var chunk := source.get_buffer(COPY_BYTES)
		if chunk.is_empty():
			return "the file can't be read to its end"
		if not target.store_buffer(chunk):
			return error_string(target.get_error())
	var size := source.get_length()
	target.close()
	# What didn't fit on the device may only show once the file is closed.
	var written := FileAccess.open(to, FileAccess.READ)
	if written == null or written.get_length() != size:
		return "the file was not written completely"
	return ""
