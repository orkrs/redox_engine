extends SceneTree

func _initialize() -> void:
	call_deferred("_sample")

func _sample() -> void:
	var scene := Node3D.new()
	root.add_child(scene)
	var actors: Array[Node3D] = []
	for i in range(4):
		var actor := Node3D.new()
		scene.add_child(actor)
		actors.append(actor)
	actors[3].hide()
	var history := UndoRedo.new()
	history.create_action("Isolate leaves")
	history.add_do_method(actors[2].hide)
	history.add_undo_method(actors[2].show)
	history.commit_action()
	var hidden := [actors[0].visible, actors[1].visible, actors[2].visible, actors[3].visible]
	var ok := hidden == [true, true, false, false] and history.undo()
	var restored := [actors[0].visible, actors[1].visible, actors[2].visible, actors[3].visible]
	ok = ok and restored == [true, true, true, false]
	print("GODOT_ISOLATE_LEAVES_UNDO ", ok, " before_undo=", hidden, " after_undo=", restored)
	history.free()
	quit(0 if ok else 1)
