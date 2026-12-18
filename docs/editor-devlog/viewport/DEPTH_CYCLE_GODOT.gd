extends SceneTree

func _initialize():
	var root = Node3D.new()
	for fixture in [[202, 0.0, 0.0], [201, 0.0, 2.0], [203, 3.0, 1.0]]:
		var box = MeshInstance3D.new()
		var mesh = BoxMesh.new()
		mesh.size = Vector3.ONE
		box.mesh = mesh
		box.name = "Actor%d" % fixture[0]
		box.position = Vector3(fixture[1], 0.0, fixture[2])
		root.add_child(box)
		box.owner = root
	var packed = PackedScene.new()
	assert(packed.pack(root) == OK)
	assert(ResourceSaver.save(packed, "res://cubes.tscn") == OK)
	root.free()
	var restored = load("res://cubes.tscn").instantiate()
	var origin = Vector3(0.0, 0.0, 5.0)
	var hits = []
	for box in restored.get_children():
		var local_hit = box.get_aabb().intersects_ray(origin - box.position, Vector3.FORWARD)
		if local_hit != null:
			hits.append([origin.distance_to(local_hit + box.position), box.name])
	hits.sort_custom(func(a, b): return a[0] < b[0])
	assert(hits == [[2.5, &"Actor201"], [4.5, &"Actor202"]])
	print("DEPTH_CYCLE_GODOT saved BoxMesh AABB order and distances: ", hits)
	restored.free()
	quit()
