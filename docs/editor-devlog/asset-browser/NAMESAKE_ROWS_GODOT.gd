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
	quit(0 if all_ok else 1)
