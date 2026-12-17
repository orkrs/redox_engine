extends SceneTree

func _initialize():
    run.call_deferred()

func run():
    var actor := Node3D.new()
    actor.position = Vector3(.25,-.25,0)
    root.add_child(actor)
    var doc := GLTFDocument.new()
    var state := GLTFState.new()
    assert(doc.append_from_file("res://two_bone_nonidentity_mesh_node.gltf",state) == OK)
    var imported := doc.generate_scene(state) as Node3D
    assert(imported != null)
    actor.add_child(imported)
    var bones := imported.find_children("*","Skeleton3D",true,false)[0] as Skeleton3D
    var mesh := imported.find_children("*","MeshInstance3D",true,false)[0] as MeshInstance3D
    var player := imported.find_children("*","AnimationPlayer",true,false)[0] as AnimationPlayer
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    player.play("Lift")
    assert(mesh.global_transform.is_equal_approx(actor.global_transform))
    var vertices: Array[Vector3] = [Vector3(-1.1,.3,0),Vector3(1.1,.3,0)]
    for t in [0.0,.75]:
        player.seek(t,true)
        bones.force_update_all_bone_transforms()
        var actual: Array[Vector3] = []
        for i in range(2):
            var bone := mesh.skin.get_bind_bone(i)
            if bone < 0:
                bone = bones.find_bone(mesh.skin.get_bind_name(i))
            var v := mesh.global_transform * (bones.get_bone_global_pose(bone) * (mesh.skin.get_bind_pose(i) * vertices[i]))
            var expected := actor.global_transform * (vertices[i] + Vector3(0,t if i==1 else 0,0))
            assert(v.is_equal_approx(expected),"want %s got %s" % [expected,v])
            actual.append(v)
        print("Godot Lift ",t," weighted vertices ",actual)
    print("Godot glTF nonidentity skinned node ignored; independent actor and joints preserved PASS")
    quit()
