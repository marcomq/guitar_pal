extends RefCounted
## The song on screen: its parts in the order they were recorded, and how they were arranged.

var name := ""
## Slots in the order they were recorded: the song when it was not arranged.
var order: Array[int] = []
## [slot, times] pairs; empty: the recording order, once each.
var arranged: Array = []
## The entry `next_after` went to last: a part may come more than once.
var _at := -1
## The song as it was before a part was deleted, for undo: the part's `slot`, `order` and `arranged` before, and
## the `rest` of the arrangement after; empty when nothing was deleted.
var _before_delete := {}
## The arrangement of a song being loaded, applied once its loops are in.
var _loading := {}


## The song as [slot, times]: as arranged, else the recording order once each; only parts that hold a loop.
func entries() -> Array:
	if arranged.is_empty():
		return order.map(func(slot: int) -> Array: return [slot, 1])
	return arranged.filter(func(e: Array) -> bool: return e[0] in order)


## `entries` as the engine takes them: slot, times, slot, times, ...
func to_flat() -> PackedInt32Array:
	var flat := PackedInt32Array()
	for e in entries():
		flat.append(e[0])
		flat.append(e[1])
	return flat


## The slot of the entry after the one with `slot`, which plays now (-1: none, so the first); `at` is its index
## while the song plays, else -1. After the last comes the first.
func next_after(slot: int, at: int) -> int:
	var slots := entries().map(func(e: Array) -> int: return e[0])
	if slots.is_empty():
		return -1
	if at >= 0:
		_at = at
	if _at >= slots.size() or _at < 0 or slots[_at] != slot:
		_at = slots.find(slot)
	_at = (_at + 1) % slots.size()
	return slots[_at]


func add(slot: int) -> void:
	if not slot in order:
		order.append(slot)


## No parts any more; the name stays.
func clear() -> void:
	order.clear()
	arranged.clear()
	_loading = {}


## What `begin_loading` takes.
func to_data() -> Dictionary:
	return {"order": order, "song": arranged, "name": name}


## The loops of a saved song are on their way in, one for each of `slots`; `data` is its `to_data`. Where the two
## differ, the loops decide.
func begin_loading(data: Dictionary, song_name: String, slots: Array) -> void:
	clear()
	name = song_name
	var saved: Array = data.get("order", [])
	var wanted := saved.filter(func(s: int) -> bool: return s in slots)
	wanted.append_array(slots.filter(func(s: int) -> bool: return not s in wanted))
	_loading = {"order": wanted, "song": data.get("song", [])}


func is_loading() -> bool:
	return not _loading.is_empty()


## A loop came in; with the last one of a loaded song, its order and arrangement are back.
func loaded(slot: int) -> void:
	add(slot)
	var wanted: Array = _loading.get("order", [])
	if not is_loading() or not wanted.all(func(s: int) -> bool: return s in order):
		return
	order.assign(wanted)
	arranged = _loading.get("song", [])
	_loading = {}


## Takes a deleted part out of the order and the arrangement, and remembers both for `restore`.
func remove(slot: int) -> void:
	var before := {"slot": slot, "order": order.duplicate(), "arranged": arranged}
	order.erase(slot)
	arranged = arranged.filter(func(e: Array) -> bool: return e[0] != slot)
	before.rest = arranged.duplicate(true)
	_before_delete = before


## Puts a part that undo brought back where it was in the recording order, and in the arrangement unless that
## was changed since.
func restore(slot: int) -> void:
	if slot in order:
		return
	if _before_delete.get("slot", -1) != slot:
		order.append(slot)
		return
	order.insert(mini(_before_delete.order.find(slot), order.size()), slot)
	if arranged == _before_delete.rest:
		arranged = _before_delete.arranged
	_before_delete = {}
