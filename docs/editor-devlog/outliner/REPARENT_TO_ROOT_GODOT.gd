extends SceneTree

func _initialize() -> void:
	call_deferred("_sample")

func _sample() -> void:
	var scene := Node3D.new()
	root.add_child(scene)
	var parent := Node3D.new()
	scene.add_child(parent)
	parent.position = Vector3(4, 2, -3)
	parent.rotation.y = PI / 2.0
	parent.scale = Vector3.ONE * 2.0
	var child := Node3D.new()
	parent.add_child(child)
	child.position = Vector3(1, 0.5, -2)
	var previous := child.global_transform
	child.reparent(scene, true)
	var valid := child.get_parent() == scene and child.global_transform.is_equal_approx(previous)
	valid = valid and child.global_position.is_equal_approx(Vector3(0, 3, -5))
	print("GODOT_REPARENT_TO_ROOT_KEEP_WORLD ", valid, " origin=", child.global_position)
	child.reparent(parent, true)
	valid = valid and child.get_parent() == parent and child.global_transform.is_equal_approx(previous)
	print("GODOT_REPARENT_ONTO_PARENT_KEEP_WORLD ", valid, " origin=", child.global_position)
	quit(0 if valid else 1)
