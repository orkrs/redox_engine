extends SceneTree

func _initialize():
    var camera = Camera3D.new()
    camera.name = "A"
    var b = Node3D.new()
    b.name = "B"
    var c = Node3D.new()
    c.name = "C"
    camera.add_child(b)
    b.add_child(c)
    b.owner = camera
    c.owner = camera
    var packed = PackedScene.new()
    assert(packed.pack(camera) == OK)
    assert(ResourceSaver.save(packed, "res://filter.tscn") == OK)
    camera.free()
    var restored = ResourceLoader.load("res://filter.tscn", "PackedScene", ResourceLoader.CACHE_MODE_IGNORE).instantiate()
    var equivalent_match = []
    for node in [restored, restored.get_node("B"), restored.get_node("B/C")]:
        if "a" in String(node.name).to_lower() and node is Camera3D:
            equivalent_match.append(String(node.name))
    assert(equivalent_match == ["A"])
    print("GODOT_OUTLINER_INTERSECTION name+type=", equivalent_match)
    restored.free()
    quit()
