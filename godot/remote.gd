extends AcceptDialog
## The transport works even when microphone permission was denied.
const CAMERA := "android.permission.CAMERA"
var guitar: Node
var status := Label.new()
var feedback := Label.new()
var preview := TextureRect.new()
var code := LineEdit.new()
var ip := LineEdit.new()
var song := LineEdit.new()
var track := SpinBox.new()
var bpm := SpinBox.new()
var slot := SpinBox.new()
var share := CheckButton.new()
var live := CheckButton.new()
var click := CheckButton.new()
var box := VBoxContainer.new()
var feed: CameraFeed
var camera_texture: CameraTexture
var camera_material := ShaderMaterial.new()
var scanning := false
var camera_deadline := 0
var scroll: ScrollContainer
var invitation := ""
var elapsed := 0.0
var submitted_invitation := ""
var badge: Button
## Whether a take or a loading song must not be disturbed by a question.
var busy := func() -> bool: return false
var question: ConfirmationDialog
var asked := false
signal transfer_status(text: String)


func setup(node: Node, button: Button) -> void:
	guitar = node
	badge = button
	title = "Looper & Ableton"
	ok_button_text = "Done"
	feedback.text = guitar.remote_init(ProjectSettings.globalize_path("user://devices"))
	scroll = ScrollContainer.new()
	scroll.horizontal_scroll_mode = ScrollContainer.SCROLL_MODE_DISABLED
	scroll.custom_minimum_size = Vector2(560, 780)
	add_child(scroll)
	box.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	box.add_theme_constant_override("separation", 14)
	scroll.add_child(box)
	for label in [status, feedback]:
		label.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
		box.add_child(label)
	if OS.get_name() == "macOS":
		_toggle(live, "Enable AbletonOSC on this Mac", "live")
	_heading("Ableton Live · Session")
	var row := _row()
	_button(row, "▶ Play", func(): _act("play"))
	_button(row, "■ Stop", func(): _act("stop"))
	_toggle(click, "Metronome", "click")
	row = _row()
	_number(row, bpm, 30, 300, 120, "BPM")
	_button(row, "Set tempo", func(): _act("tempo", "", int(bpm.value)))
	song.placeholder_text = "Song name"
	_field(song)
	row = _row()
	_number(row, track, 1, 128, 1, "Track")
	_button(row, "● New take", func(): _act("take", song.text, int(track.value) - 1))
	_heading("Shared looper")
	if OS.get_name() == "Android":
		_button(box, "Sync current sessions", func(): _act("sync_session"))
	_toggle(share, "Record here · play on Mac", "share")
	_heading("This mutes this device. The mic can pick up the Mac speakers.")
	row = _row()
	_number(row, slot, 1, 8, 1, "Slot")
	_button(row, "Send", func(): _act("send", "", int(slot.value)-1))
	_button(row, "Play Mac slot", func(): _act("loop_play", "", int(slot.value)-1))
	_button(row, "Stop", func(): _act("loop_stop"))
	var device_start := box.get_child_count()
	_heading("Devices")
	if OS.get_name() == "macOS":
		ip.placeholder_text = "Mac Wi-Fi IPv4 address"
		for address in IP.get_local_addresses():
			if address.begins_with("192.168.") or address.begins_with("10."):
				ip.text = address
				break
		_field(ip)
		row = _row()
		_button(row, "Pair phone", func(): _act("pair", ip.text.strip_edges()))
		_button(row, "Resume sharing", func(): _act("host"))
	preview.expand_mode = TextureRect.EXPAND_IGNORE_SIZE
	preview.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
	preview.texture_filter = CanvasItem.TEXTURE_FILTER_NEAREST
	preview.custom_minimum_size = Vector2(0, 510)
	preview.hide()
	box.add_child(preview)
	camera_material.shader = preload("res://camera_preview.gdshader")
	preview.resized.connect(func():
		camera_material.set_shader_parameter("preview_size", preview.size))
	code.placeholder_text = "Paste the Mac invitation or leave empty to reconnect"
	_field(code)
	row = _row()
	if OS.get_name() == "Android":
		get_tree().on_request_permissions_result.connect(_permission)
		_button(row, "Scan QR", _scan)
	_button(row, "Connect", _connect_mac)
	_button(row, "Disconnect", func(): _act("disconnect"))
	_button(box, "Forget paired device", _forget)
	var device_controls := box.get_children().slice(device_start)
	# Keep setup within reach on the phone without scrolling past the DAW controls.
	for i in device_controls.size():
		box.move_child(device_controls[i], i + 2)
	visibility_changed.connect(func():
		if not visible:
			_close_camera())


func _row() -> HBoxContainer:
	var row := HBoxContainer.new()
	row.add_theme_constant_override("separation", 8)
	box.add_child(row)
	return row


func _heading(text: String) -> void:
	var label := Label.new()
	label.text = text
	label.autowrap_mode = TextServer.AUTOWRAP_WORD_SMART
	box.add_child(label)


func _button(parent: Node, text: String, action: Callable) -> void:
	var b := Button.new()
	b.text = text
	b.custom_minimum_size.y = 76
	b.size_flags_horizontal = Control.SIZE_EXPAND_FILL
	b.pressed.connect(action)
	parent.add_child(b)


func _field(field: LineEdit) -> void:
	field.custom_minimum_size.y = 66
	box.add_child(field)


func _toggle(toggle: CheckButton, text: String, action: String) -> void:
	toggle.text = text
	toggle.custom_minimum_size.y = 64
	toggle.toggled.connect(func(on: bool): _act(action, "", int(on)))
	box.add_child(toggle)


func _number(row: Node, field: SpinBox, low: int, high: int, initial: int, prefix: String) -> void:
	field.min_value = low
	field.max_value = high
	field.value = initial
	field.prefix = prefix
	field.custom_minimum_size.x = 150
	row.add_child(field)


func _forget() -> void:
	var confirm := ConfirmationDialog.new()
	confirm.dialog_text = "Remove the pairing and device keys?"
	add_child(confirm)
	confirm.confirmed.connect(func(): _act("forget"))
	confirm.visibility_changed.connect(func():
		if not confirm.visible:
			confirm.queue_free())
	confirm.popup_centered()


## Once per start, as soon as the Mac is found: play there? Waits until nothing else needs the screen.
func _offer_share(view: Dictionary) -> void:
	if not view.connected:
		if is_instance_valid(question):
			question.queue_free()
			question = null
			asked = false
		return
	if asked:
		return
	if view.shared or visible:
		asked = true
		return
	var windows := get_parent().find_children("*", "Window", true, false)
	if busy.call() or windows.any(func(w: Window) -> bool: return w.visible):
		return
	asked = true
	var dialog := ConfirmationDialog.new()
	question = dialog
	dialog.title = "Mac found"
	dialog.dialog_text = "Record here and play on the Mac?\nThis device is then muted."
	dialog.ok_button_text = "Yes"
	dialog.cancel_button_text = "Not now"
	dialog.confirmed.connect(func(): _act("share", "", 1))
	dialog.visibility_changed.connect(func():
		if not dialog.visible:
			dialog.queue_free())
	# Next to this dialog, not in it: a child of a hidden window doesn't show.
	add_sibling(dialog)
	dialog.popup_centered_clamped(Vector2i(600, 260), 0.95)


func _act(action: String, arg := "", value := 0) -> void:
	feedback.text = guitar.remote_action(action, arg, value)


func _connect_mac() -> void:
	_close_camera()
	# The Android export targets SDK 36. INTERNET is granted at install time.
	var submitted := code.text.strip_edges()
	_act("connect", submitted)
	if feedback.text.is_empty():
		submitted_invitation = submitted


func _permission(permission: String, granted: bool) -> void:
	if permission == CAMERA and visible:
		if granted:
			_start_camera()
		else:
			feedback.text = "Camera denied. Allow it in Android settings or paste the invitation."


func _scan() -> void:
	if OS.request_permission(CAMERA):
		_start_camera()
	else:
		feedback.text = "Allow the camera or paste the invitation."


func _start_camera() -> void:
	if scanning:
		return
	CameraServer.monitoring_feeds = true
	scanning = true
	camera_deadline = Time.get_ticks_msec() + 5000
	feedback.text = "Opening camera…"


func _close_camera() -> void:
	if not scanning:
		return
	scanning = false
	if feed:
		feed.feed_is_active = false
		feed = null
	CameraServer.monitoring_feeds = false
	camera_texture = null
	preview.texture = null
	preview.material = null
	preview.stretch_mode = TextureRect.STRETCH_KEEP_ASPECT_CENTERED
	preview.texture_filter = CanvasItem.TEXTURE_FILTER_NEAREST
	preview.hide()


func _read_camera() -> void:
	if camera_deadline > 0 and Time.get_ticks_msec() >= camera_deadline:
		_camera_failed()
		return
	if not feed:
		for candidate in CameraServer.feeds():
			if not candidate.formats.is_empty() and (not feed or candidate.get_position() == CameraFeed.FEED_BACK):
				feed = candidate
		if not feed:
			return
		var format_index := 0
		var best_distance := INF
		for i in feed.formats.size():
			var format: Dictionary = feed.formats[i]
			var width := int(format.get("width", 0))
			var height := int(format.get("height", 0))
			if mini(width, height) >= 480:
				var distance := absf(maxi(width, height) - 1280)
				if distance < best_distance:
					format_index = i
					best_distance = distance
		if not feed.set_format(format_index, {}):
			_camera_failed()
			return
		feed.feed_is_active = true
		if not feed.feed_is_active:
			_camera_failed()
			return
		camera_texture = CameraTexture.new()
		camera_texture.camera_feed_id = feed.get_id()
		return
	var separate := feed.get_datatype() == CameraFeed.FEED_YCBCR_SEP
	camera_texture.which_feed = CameraServer.FEED_Y_IMAGE if separate else CameraServer.FEED_RGBA_IMAGE
	var frame := camera_texture.get_image()
	if frame == null or frame.is_empty():
		return
	if camera_deadline > 0:
		camera_deadline = 0
		feedback.text = "Point the camera at the Mac QR code."
		# The Android app is portrait. Landscape camera buffers are in sensor orientation.
		var turn := 0
		if frame.get_width() > frame.get_height():
			turn = -1 if feed.get_position() == CameraFeed.FEED_FRONT else 1
		camera_material.set_shader_parameter("quarter_turn", turn)
		camera_material.set_shader_parameter("luma_only", separate)
		camera_material.set_shader_parameter("preview_size", preview.size)
		preview.stretch_mode = TextureRect.STRETCH_SCALE
		preview.texture_filter = CanvasItem.TEXTURE_FILTER_LINEAR
		preview.texture = camera_texture
		preview.material = camera_material
		preview.show()
		scroll.ensure_control_visible.call_deferred(preview)
	if frame.get_format() == Image.FORMAT_R8:
		frame = Image.create_from_data(frame.get_width(), frame.get_height(), false, Image.FORMAT_L8, frame.get_data())
	else:
		frame.convert(Image.FORMAT_L8)
	var text: String = guitar.pairing_scan(frame.get_width(), frame.get_data())
	if text.begins_with("{") and text.contains("server_key"):
		code.text = text
		_connect_mac()


func _camera_failed() -> void:
	_close_camera()
	feedback.text = "Camera unavailable. Try Scan QR again or paste the invitation."


func _process(delta: float) -> void:
	elapsed += delta
	if elapsed < 0.35:
		return
	elapsed = 0.0
	if scanning:
		_read_camera()
	var raw: String = guitar.remote_status()
	if raw.is_empty():
		return
	var view: Dictionary = JSON.parse_string(raw)
	var state: Dictionary = view.status
	transfer_status.emit(view.message if view.shared else "")
	share.set_pressed_no_signal(view.shared)
	live.set_pressed_no_signal(view.live)
	if view.shared:
		badge.text = "MAC" if view.connected else "OFFLINE"
	else:
		badge.text = "DAW ●" if view.connected else "DAW"
	_offer_share(view)
	if view.connected and not submitted_invitation.is_empty():
		if code.text.strip_edges() == submitted_invitation:
			code.clear()
		submitted_invitation = ""
	if not visible:
		return
	var lines := PackedStringArray()
	for line in [view.connection, view.message, state.error]:
		if line != "":
			lines.append(line)
	if state.playing != null:
		lines.append("Mac playing slot %d" % (int(state.playing) + 1))
	if state.daw != null:
		var daw: Dictionary = state.daw
		click.set_pressed_no_signal(daw.metronome)
		var mode := "Recording" if daw.recording else ("Playing" if daw.playing else "Stopped")
		lines.append("%s · %.1f BPM · %s" % [mode, daw.tempo, daw.clip])
	status.text = "\n".join(lines)
	if invitation != view.invitation:
		invitation = view.invitation
		code.text = invitation
		preview.visible = not invitation.is_empty()
		if preview.visible:
			var pixels: PackedByteArray = guitar.pairing_qr(invitation)
			var width := int(sqrt(pixels.size()))
			var image := Image.create_from_data(width, width, false, Image.FORMAT_L8, pixels)
			preview.texture = ImageTexture.create_from_image(image)
