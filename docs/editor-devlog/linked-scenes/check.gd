extends SceneTree
func _initialize():
    var source := load("res://source.tscn") as PackedScene
    var consumer := load("res://consumer.tscn") as PackedScene
    var level := consumer.instantiate()
    var a := level.get_node("AssemblyA") as Node3D
    var b := level.get_node("AssemblyB") as Node3D
    var origin := source.instantiate() as Node3D
    assert(a != b and a.get_node("Part") != b.get_node("Part"))
    assert(a.scene_file_path == b.scene_file_path and a.scene_file_path == "res://source.tscn")
    assert(a.position.x == 4 and b.position.x == 0 and origin.position.x == 0)
    assert(a.get_node("Part").position.x == 1 and b.get_node("Part").position.x == 1)
    print("GODOT_PACKED_SCENE_PASS: same linked source, separate children, independent saved root override")
    origin.free()
    level.free()
    quit()
