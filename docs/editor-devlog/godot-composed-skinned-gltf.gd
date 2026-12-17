extends SceneTree

func _initialize():
    run.call_deferred()

func rig(parent: Node3D, doc: GLTFDocument, state: GLTFState) -> Array:
    var root_node := doc.generate_scene(state) as Node3D
    assert(root_node != null)
    parent.add_child(root_node)
    var player := root_node.find_children("*", "AnimationPlayer", true, false)[0] as AnimationPlayer
    var bones := root_node.find_children("*", "Skeleton3D", true, false)[0] as Skeleton3D
    var mesh := root_node.find_children("*", "MeshInstance3D", true, false)[0] as MeshInstance3D
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    assert(player.has_animation("Lift"))
    player.play("Lift")
    return [player, bones, mesh]

func check(parts: Array, actor: Node3D, time: float, label: String):
    var player := parts[0] as AnimationPlayer
    var bones := parts[1] as Skeleton3D
    var mesh := parts[2] as MeshInstance3D
    player.seek(time, true)
    bones.force_update_all_bone_transforms()
    assert(mesh.skin.get_bind_count() == 2)
    assert(mesh.global_transform.is_equal_approx(actor.global_transform))
    var source: Array[Vector3] = [Vector3(-1.1, .3, 0), Vector3(1.1, .3, 0)]
    var actual: Array[Vector3] = []
    for i in range(2):
        var bone := mesh.skin.get_bind_bone(i)
        if bone < 0:
            bone = bones.find_bone(mesh.skin.get_bind_name(i))
        assert(bone >= 0)
        var v: Vector3 = bones.get_bone_global_pose(bone) * (mesh.skin.get_bind_pose(i) * source[i])
        var expected: Vector3 = source[i] + Vector3(0, time if i == 1 else 0, 0)
        assert(v.is_equal_approx(expected), "joint %d got %s expected %s" % [i,v,expected])
        var world_v: Vector3 = mesh.global_transform * v
        assert(world_v.is_equal_approx(actor.global_transform * expected))
        actual.append(world_v)
    print(label, " Lift=", time, " two actual weighted vertices=", actual)

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var a := Node3D.new()
    var b := Node3D.new()
    scene.add_child(a)
    scene.add_child(b)
    a.position = Vector3(-1.5,-.125,0)
    a.quaternion = Quaternion(Vector3.RIGHT, PI/6.0)
    a.scale = Vector3(.9,.75,.5)
    b.position = Vector3(1.5,-.125,0)
    var doc_a := GLTFDocument.new()
    var doc_b := GLTFDocument.new()
    var state_a := GLTFState.new()
    var state_b := GLTFState.new()
    assert(doc_a.append_from_file("res://composed-skin.gltf",state_a) == OK)
    assert(doc_b.append_from_file("res://composed-skin.gltf",state_b) == OK)
    var first := rig(a,doc_a,state_a)
    var second := rig(b,doc_b,state_b)
    check(first,a,0,"control rest")
    check(second,b,.25,"B control")
    check(first,a,.75,"skin only")
    a.position.x = -1.375
    a.quaternion = Quaternion(Vector3.RIGHT, PI/6.0) * Quaternion(Vector3.UP, PI/6.0)
    a.scale = Vector3(1.125,.75,.5)
    check(first,a,0,"authored-only actor")
    check(first,a,.75,"combined actor + Lift")
    # Read B's live skeleton before reseeking it: A must not have advanced it.
    var other := second[1] as Skeleton3D
    assert(is_equal_approx(other.get_bone_global_pose(other.find_bone("Mover")).origin.y,.25))
    check(second,b,.25,"B after A posed")
    print("Godot actual imported bone/skin matrices and independent instances PASS")
    quit()
