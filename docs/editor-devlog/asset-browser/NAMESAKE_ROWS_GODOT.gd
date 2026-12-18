extends SceneTree

func _initialize() -> void:
	var all_ok := true
	for folder in ["first", "second"]:
		var source := "res://%s/Shared.gltf" % folder
		var state := GLTFState.new()
		var importer := GLTFDocument.new()
		if importer.append_from_file(source, state) != OK:
			quit(1)
			return
		var actor := importer.generate_scene(state)
		if actor == null:
			quit(1)
			return
		actor.set_meta("source_witness", source)
		var pack := PackedScene.new()
		var target := "res://%s/Shared.tscn" % folder
		all_ok = all_ok and pack.pack(actor) == OK and ResourceSaver.save(pack, target) == OK
		actor.free()
	for folder in ["first", "second"]:
		var pack := ResourceLoader.load("res://%s/Shared.tscn" % folder) as PackedScene
		if pack == null:
			quit(1)
			return
		var actor := pack.instantiate()
		all_ok = all_ok and actor.get_meta("source_witness") == "res://%s/Shared.gltf" % folder
		actor.free()
	print("GODOT_NAMESAKES_ROUNDTRIP ", all_ok)
	var first := "res://first/Shared.gltf"
	var second := "res://second/Shared.gltf"
	var source_bytes := FileAccess.get_file_as_bytes(second)
	all_ok = all_ok and not source_bytes.is_empty()
	all_ok = all_ok and DirAccess.remove_absolute(second) == OK
	var missing := GLTFDocument.new().append_from_file(second, GLTFState.new())
	var peer := GLTFDocument.new().append_from_file(first, GLTFState.new())
	var output := FileAccess.open(second, FileAccess.WRITE)
	if output == null:
		quit(1)
		return
	output.store_buffer(source_bytes)
	output.close()
	var restored := GLTFDocument.new().append_from_file(second, GLTFState.new())
	all_ok = all_ok and missing != OK and peer == OK and restored == OK
	print("GODOT_NAMESAKE_SOURCE_LIFECYCLE ", all_ok, " missing=", missing, " peer=", peer, " restored=", restored)
	quit(0 if all_ok else 1)
