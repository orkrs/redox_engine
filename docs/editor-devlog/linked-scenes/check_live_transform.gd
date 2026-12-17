extends SceneTree

func _initialize():
    run.call_deferred()

func run():
    var scene := load("res://consumer.tscn") as PackedScene
    var level := scene.instantiate()
    root.add_child(level)
    var a := level.get_node("AssemblyA") as Node3D
    var b := level.get_node("AssemblyB") as Node3D
    a.position.x=0.0
    var child := a.get_node("Part") as Node3D
    var peer := b.get_node("Part") as Node3D
    assert(is_equal_approx(child.global_position.x,1.0))
    assert(is_equal_approx(peer.global_position.x,1.0))
    for value in [8.0,0.0,8.0]:
        a.position.x=value
        assert(is_equal_approx(child.global_position.x,value+1))
        assert(is_equal_approx(peer.global_position.x,1.0))
    print("GODOT_LINKED_TRANSFORM_PASS child X=1→9→1→9, peer X=1")
    level.free()
    quit()
