extends SceneTree

func _initialize():
    var source := load("res://source.tscn") as PackedScene
    var consumer := load("res://consumer.tscn") as PackedScene
    var level := consumer.instantiate()
    level.get_node("AssemblyA").position.x = 8
    var added := source.instantiate() as Node3D
    level.add_child(added)
    added.name = "AssemblyC"
    added.owner = level
    assert(level.get_child_count() == 3)
    level.remove_child(added)
    assert(level.get_child_count() == 2)
    level.add_child(added)
    added.owner = level
    assert(level.get_child_count() == 3)
    var saved := PackedScene.new()
    assert(saved.pack(level) == OK)
    assert(ResourceSaver.save(saved, "res://resaved.tscn") == OK)
    var reopened := (ResourceLoader.load("res://resaved.tscn", "", ResourceLoader.CACHE_MODE_IGNORE) as PackedScene).instantiate()
    assert(reopened.get_node("AssemblyA").position.x == 8)
    assert(reopened.get_node("AssemblyB").position.x == 0)
    var instance := reopened.get_node("AssemblyC") as Node3D
    assert(instance.position.x == 0 and instance.scene_file_path == "res://source.tscn")
    assert(instance.get_node("Part").position.x == 1)
    print("GODOT_PACKED_SCENE_ADD_REMOVE_PASS")
    level.free()
    reopened.free()
    quit()
