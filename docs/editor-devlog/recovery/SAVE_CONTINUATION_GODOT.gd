extends SceneTree

func _initialize():
    var actor = Node2D.new()
    actor.name = "Preserve me"
    actor.position.x = 8.0
    var packed = PackedScene.new()
    assert(packed.pack(actor) == OK)
    assert(ResourceSaver.save(packed, "res://missing/path.tscn") != OK)
    assert(actor.position.x == 8.0)
    assert(ResourceSaver.save(packed, "res://preserved.tscn") == OK)
    actor.free()
    var reopened = ResourceLoader.load("res://preserved.tscn", "PackedScene", ResourceLoader.CACHE_MODE_IGNORE).instantiate()
    assert(reopened.name == "Preserve me" and reopened.position.x == 8.0)
    print("GODOT_SAVE_CONTINUATION failed write preserved draft, success reopened same actor")
    reopened.free()
    quit()
