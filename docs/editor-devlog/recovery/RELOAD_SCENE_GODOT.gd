extends SceneTree

const SCENE := "res://room.tscn"

func write_version(version: String) -> bool:
	var actor := Node3D.new()
	actor.name = version
	var pack := PackedScene.new()
	var result := pack.pack(actor) == OK and ResourceSaver.save(pack, SCENE) == OK
	actor.free()
	return result

func read_version() -> Node:
	var pack := ResourceLoader.load(SCENE, "", ResourceLoader.CACHE_MODE_IGNORE) as PackedScene
	return pack.instantiate() if pack != null else null

func _initialize() -> void:
	if not write_version("DiskV1"):
		quit(1)
		return
	var current := read_version()
	if current == null or not write_version("DiskV2"):
		if current != null:
			current.free()
		quit(1)
		return
	var next := read_version()
	var ok := current.name == "DiskV1" and next != null and next.name == "DiskV2"
	current.name = "Draft"
	var invalid := FileAccess.open(SCENE, FileAccess.WRITE)
	if invalid == null:
		current.free()
		if next != null:
			next.free()
		quit(1)
		return
	invalid.store_string("invalid scene")
	invalid.close()
	var failed := read_version()
	ok = ok and failed == null and current.name == "Draft"
	print("GODOT_EXPLICIT_RELOAD_NEW_BYTES_AND_FAILED_LOAD ", ok)
	current.free()
	if next != null:
		next.free()
	if failed != null:
		failed.free()
	quit(0 if ok else 1)
