extends SceneTree

func _initialize() -> void:
	var scene := Node3D.new()
	var original := Node3D.new()
	original.name = "DockActor"
	scene.add_child(original)
	var original_id := original.get_instance_id()
	var copy := original.duplicate() as Node3D
	scene.add_child(copy)
	var copied_id := copy.get_instance_id()
	var valid := copied_id != original_id and scene.get_child_count() == 2
	original.free()
	valid = valid and not is_instance_id_valid(original_id) and is_instance_id_valid(copied_id)
	valid = valid and scene.get_child_count() == 1 and scene.get_child(0) == copy
	print("GODOT_DUPLICATE_THEN_DELETE_ORIGINAL ", valid)
	scene.free()
	quit(0 if valid else 1)
