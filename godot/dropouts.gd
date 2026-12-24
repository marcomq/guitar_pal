extends RefCounted
## Tells when the output keeps running dry, as on a slow phone: the audio buffer is too small for it. Single dropouts
## don't count, and nothing does right after the audio started.

const GRACE_S := 3.0
## Dropouts in so many of the last `WINDOW` seconds are too many.
const BAD := 5
const WINDOW := 10
const SMALLEST := 192
const LARGEST := 384
var _count := 0
var _wait := GRACE_S
var _recent: Array[bool] = []


func on_started() -> void:
	_count = 0
	_wait = GRACE_S
	_recent.clear()


## `count`: all dropouts since the audio started. `true` once there are too many.
func update(count: int, delta: float) -> bool:
	_wait -= delta
	if _wait > 0.0:
		_count = count
		return false
	_wait = 1.0
	_recent.append(count > _count)
	_recent = _recent.slice(-WINDOW)
	_count = count
	return _recent.count(true) >= BAD


## The size after `frames`, at most `LARGEST`.
static func larger(frames: int) -> int:
	return mini(frames * 2, LARGEST)
