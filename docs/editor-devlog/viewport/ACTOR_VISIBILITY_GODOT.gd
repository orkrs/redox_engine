extends SceneTree

func _initialize() -> void:
	call_deferred("_sample")

func _sample() -> void:
	var scene := Node3D.new()
	root.add_child(scene)
	var near := MeshInstance3D.new()
	near.name = "Near"
	near.mesh = BoxMesh.new()
	near.position.z = 2.0
	scene.add_child(near)
	near.owner = scene
	var far := MeshInstance3D.new()
	far.name = "Far"
	far.mesh = BoxMesh.new()
	scene.add_child(far)
	far.owner = scene
	var valid := near.is_visible_in_tree() and far.is_visible_in_tree()
	near.hide()
	valid = valid and not near.is_visible_in_tree() and far.is_visible_in_tree()
	near.show()
	valid = valid and near.is_visible_in_tree()
	near.hide()
	var packed := PackedScene.new()
	valid = valid and packed.pack(scene) == OK
	var path := "user://overlap.tscn"
	valid = valid and ResourceSaver.save(packed, path) == OK
	var reopened := (ResourceLoader.load(path, "", ResourceLoader.CACHE_MODE_IGNORE) as PackedScene).instantiate()
	root.add_child(reopened)
	var a := reopened.get_node("Near") as MeshInstance3D
	var b := reopened.get_node("Far") as MeshInstance3D
	valid = valid and not a.is_visible_in_tree() and b.is_visible_in_tree()
	valid = valid and a.position.z == 2.0 and b.position.z == 0.0
	print("GODOT_OVERLAP_LEAF_HIDE_REOPEN ", valid, " near=", a.is_visible_in_tree(), " far=", b.is_visible_in_tree())
	quit(0 if valid else 1)
