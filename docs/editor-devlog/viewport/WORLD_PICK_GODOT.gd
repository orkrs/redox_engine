extends SceneTree

func _initialize():
    call_deferred("_sample")

func _sample():
    var parent = Node3D.new()
    parent.position = Vector3(8, 3, 1)
    parent.rotation.y = PI / 2.0
    parent.scale = Vector3(2, 1, 3)
    var child = MeshInstance3D.new()
    child.mesh = BoxMesh.new()
    child.position = Vector3(2, 1, -1)
    child.rotation.z = 0.3
    parent.add_child(child)
    root.add_child(parent)
    var inverse = child.global_transform.affine_inverse()
    var direction = inverse.basis * Vector3.FORWARD
    var bounds = child.get_aabb()
    assert(bounds.intersects_ray(inverse * Vector3(5, 4, 8), direction) != null)
    assert(bounds.intersects_ray(inverse * Vector3(2, 1, 8), direction) == null)
    print("GODOT_WORLD_PICK transformed proxy hit; former local ray miss")
    parent.free()
    quit()
