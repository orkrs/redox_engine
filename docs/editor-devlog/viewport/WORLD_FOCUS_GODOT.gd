extends SceneTree

func _initialize():
    call_deferred("_sample")

func _sample():
    var parent = Node3D.new()
    parent.position = Vector3(8, 3, 1)
    parent.rotation.y = PI / 2.0
    parent.scale = Vector3(2, 1, 3)
    var subject = MeshInstance3D.new()
    subject.name = "Target"
    subject.mesh = BoxMesh.new()
    subject.position = Vector3(2, 1, -1)
    parent.add_child(subject)
    subject.owner = parent
    var packed = PackedScene.new()
    assert(packed.pack(parent) == OK)
    assert(ResourceSaver.save(packed, "res://focus.tscn") == OK)
    parent.free()
    var reopened = load("res://focus.tscn").instantiate()
    root.add_child(reopened)
    var child = reopened.get_node("Target")
    var world_focus = child.global_transform * child.get_aabb().get_center()
    assert(world_focus.is_equal_approx(Vector3(5, 4, -3)))
    print("GODOT_WORLD_FOCUS ", world_focus)
    reopened.free()
    quit()
