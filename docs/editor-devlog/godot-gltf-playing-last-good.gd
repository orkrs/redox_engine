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
    var b := imported("res://b-good.gltf")
    var pa := player(a)
    var pb := player(b)
    pa.play("Lift")
    pb.play("Lift")
    pa.seek(.375,true)
    pb.seek(.75,true)
    check(a,.375)
    check(b,.75)
    var rejected := GLTFDocument.new().append_from_file("res://b-short.gltf",GLTFState.new())
    print("short BIN import result=",rejected)
    pa.seek(.4375,true)
    pb.seek(.8125,true)
    check(a,.4375)
    check(b,.8125)
    var fresh := imported("res://b-repaired.gltf")
    var pf := player(fresh)
    pa.seek(.5,true)
    pf.play("Lift")
    pf.seek(.875,true)
    check(a,.5)
    check(fresh,.4375)
    print("GODOT_PLAYING_LAST_GOOD_PASS: separate already loaded A/B unchanged by attempted import; repaired B sampled at .875 gives Mover Y=.4375")
    quit()
