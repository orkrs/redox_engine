extends SceneTree
func _initialize():
    var actor = Node2D.new()
    actor.position.x = 2.0
    var packed = PackedScene.new()
    assert(packed.pack(actor) == OK)
    assert(ResourceSaver.save(packed, "res://checkpoint-2.tscn") == OK)
    actor.free()
    var file = FileAccess.open("res://checkpoint-3.tscn", FileAccess.WRITE)
    file.store_string("not a scene")
    file = null
    assert(ResourceLoader.load("res://checkpoint-3.tscn", "PackedScene", ResourceLoader.CACHE_MODE_IGNORE) == null)
    var fallback = ResourceLoader.load("res://checkpoint-2.tscn", "PackedScene", ResourceLoader.CACHE_MODE_IGNORE)
    assert(fallback is PackedScene)
    var restored = fallback.instantiate()
    assert(restored.position.x == 2.0)
    print("GODOT_CHECKPOINT_LOADER newest invalid, older PackedScene x=", restored.position.x)
    restored.free()
    quit()
