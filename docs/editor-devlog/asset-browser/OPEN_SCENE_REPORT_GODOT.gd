extends SceneTree

func _initialize() -> void:
	var all_ok := true
	for folder in ["first", "second"]:
		var actor := Node3D.new()
		actor.name = folder
		var pack := PackedScene.new()
		all_ok = all_ok and pack.pack(actor) == OK
		all_ok = all_ok and ResourceSaver.save(pack, "res://%s/Same.tscn" % folder) == OK
		actor.free()
	var second := ResourceLoader.load("res://second/Same.tscn", "", ResourceLoader.CACHE_MODE_IGNORE) as PackedScene
	if second == null:
		quit(1)
		return
	var current := second.instantiate()
	all_ok = all_ok and current.name == "second"
	current.name = "unsaved draft"
	var broken := FileAccess.open("res://first/Same.tscn", FileAccess.WRITE)
	if broken == null:
		current.free()
		quit(1)
		return
	broken.store_string("invalid saved scene")
	broken.close()
	var failed := ResourceLoader.load("res://first/Same.tscn", "", ResourceLoader.CACHE_MODE_IGNORE)
	all_ok = all_ok and failed == null and current.name == "unsaved draft"
	print("GODOT_OPEN_EXACT_SCENE_AND_KEEP_DRAFT ", all_ok)
	current.free()
	quit(0 if all_ok else 1)
