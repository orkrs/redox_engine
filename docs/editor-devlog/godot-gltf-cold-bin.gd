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
    var b_bin := ProjectSettings.globalize_path("res://B.bin")
    if FileAccess.file_exists(b_bin):
        assert(DirAccess.remove_absolute(b_bin)==OK)
    var a := imported("res://a.gltf")
    var pa := player(a)
    pa.play("Lift")
    pa.seek(.125,true)
    check(a,.125)
    var result := GLTFDocument.new().append_from_file("res://b.gltf",GLTFState.new())
    print("COLD_MISSING_BIN_IMPORT_STATUS=",result)
    assert(result != OK)
    var fout := FileAccess.open(b_bin,FileAccess.WRITE)
    assert(fout != null)
    fout.store_buffer(FileAccess.get_file_as_bytes("res://Lift.bin"))
    fout.close()
    var b := imported("res://b.gltf")
    var pb := player(b)
    pb.play("Lift")
    pb.seek(.5,true)
    check(a,.125)
    check(b,.5)
    assert(DirAccess.remove_absolute(b_bin)==OK)
    print("GODOT_COLD_BIN_PASS: A=.125 unchanged, restored B=.5")
    quit()
