extends SceneTree

func _initialize():
    run.call_deferred()

func imported(path: String) -> Node3D:
    var doc := GLTFDocument.new()
    var state := GLTFState.new()
    assert(doc.append_from_file(path,state) == OK)
    var scene := doc.generate_scene(state) as Node3D
    assert(scene != null)
    root.add_child(scene)
    return scene

func player(scene: Node3D) -> AnimationPlayer:
    var result := scene.find_children("*","AnimationPlayer",true,false)[0] as AnimationPlayer
    result.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    return result

func check(scene: Node3D, y: float):
    var prop := scene.find_child("StaticGreen",true,false) as MeshInstance3D
    var bones := scene.find_children("*","Skeleton3D",true,false)[0] as Skeleton3D
    bones.force_update_all_bone_transforms()
    assert(is_equal_approx(bones.get_bone_global_pose(bones.find_bone("Mover")).origin.y,y))
    assert(prop.skin == null and prop.position.is_equal_approx(Vector3(1.25,-.6,0)))
    assert(prop.scale.is_equal_approx(Vector3(.35,.45,1.0)))

func run():
    var a := imported("res://a.gltf")
    var b := imported("res://a.gltf")
    var pa := player(a)
    var pb := player(b)
    pa.play("Lift")
    pb.play("Lift")
    pa.seek(.375,true)
    pb.seek(.75,true)
    check(a,.375)
    check(b,.75)
    var reimported := imported("res://b.gltf")
    var new_player := player(reimported)
    assert(not new_player.has_animation("Lift") and new_player.has_animation("UpdatedLift"))
    check(reimported,0.0)
    pa.seek(.5,true)
    check(a,.5)
    check(b,.75)
    assert(is_equal_approx(pa.current_animation_position,.5))
    assert(is_equal_approx(pb.current_animation_position,.75))
    print("GODOT_INDEPENDENT_PREVIEW_PASS: old A=.5 and B=.75 retained independently; fresh B only UpdatedLift, bind pose, static properties unchanged")
    quit()
