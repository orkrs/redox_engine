extends SceneTree

func _initialize() -> void:
	var a := Node.new()
	a.name = "Parent"
	var b := Node.new()
	b.name = "Child"
	a.add_child(b)
	b.add_child(a) # Deliberately invalid: the child cannot parent its ancestor.
	var ok := a.get_parent() == null and b.get_parent() == a
	print("GODOT_ATTEMPTED_CYCLE_PRESERVES_TREE ", ok)
	a.free()
	quit(0 if ok else 1)
