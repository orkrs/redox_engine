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

func run():
    var static_scene := imported("res://static_or_lift_two_scenes.gltf")
    var static_mesh := static_scene.find_child("StaticGreen",true,false) as MeshInstance3D
    assert(static_mesh != null and static_mesh.skin == null)
    assert(static_mesh.position.is_equal_approx(Vector3(.25,-.25,0)))
    assert(static_scene.find_child("Strip",true,false) == null)
    var clips: Array[String] = []
    for node in static_scene.find_children("*","AnimationPlayer",true,false):
        for clip_name in node.get_animation_list():
            clips.append(str(clip_name))
    print("Default glTF scene=0: StaticGreen exists, inactive skinned Strip absent; Godot generated animation names=",clips)

    var rig_scene := imported("res://rig-selected.gltf")
    var mesh := rig_scene.find_child("Strip",true,false) as MeshInstance3D
    assert(mesh != null and mesh.skin != null)
    assert(rig_scene.find_child("StaticGreen",true,false) == null)
    var players := rig_scene.find_children("*","AnimationPlayer",true,false)
    var player := players[0] as AnimationPlayer
    var bones := rig_scene.find_children("*","Skeleton3D",true,false)[0] as Skeleton3D
    assert(player.has_animation("Lift"))
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    player.play("Lift")
    player.seek(.75,true)
    bones.force_update_all_bone_transforms()
    assert(is_equal_approx(bones.get_bone_global_pose(bones.find_bone("Mover")).origin.y,.75))
    print("Default glTF scene=1: Rig Strip exists, static absent, Lift=.75 moves Mover by .75; Godot selected geometry PASS")
    quit()
