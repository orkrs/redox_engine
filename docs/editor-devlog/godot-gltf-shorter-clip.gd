extends SceneTree

func _initialize():
    run.call_deferred()

func run():
    var doc := GLTFDocument.new()
    var state := GLTFState.new()
    assert(doc.append_from_file("res://renamed.gltf", state) == OK)
    var scene := doc.generate_scene(state) as Node3D
    assert(scene != null)
    var actor := Node3D.new()
    root.add_child(actor)
    actor.position = Vector3(-.2,.1,0)
    actor.add_child(scene)
    var prop := scene.find_child("StaticGreen",true,false) as MeshInstance3D
    var strip := scene.find_child("Strip",true,false) as MeshInstance3D
    assert(prop.skin == null and strip.skin != null)
    assert(prop.global_position.is_equal_approx(Vector3(1.05,-.5,0)))
    assert(prop.global_basis.get_scale().is_equal_approx(Vector3(.35,.45,1)))
    assert(strip.global_transform.is_equal_approx(actor.global_transform))
    var skeleton := scene.find_children("*","Skeleton3D",true,false)[0] as Skeleton3D
    var player := scene.find_children("*","AnimationPlayer",true,false)[0] as AnimationPlayer
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    assert(not player.has_animation("Lift"))
    assert(player.has_animation("LiftRenamed"))
    assert(is_zero_approx(skeleton.get_bone_global_pose(skeleton.find_bone("Mover")).origin.y))
    player.play("LiftRenamed")
    var data := strip.mesh.surface_get_arrays(0)
    var vertices: PackedVector3Array = data[Mesh.ARRAY_VERTEX]
    var joints: PackedInt32Array = data[Mesh.ARRAY_BONES]
    var weights: PackedFloat32Array = data[Mesh.ARRAY_WEIGHTS]
    var width := joints.size()/vertices.size()
    for t in [0.0,0.25,0.5,0.75]:
        player.seek(t,true)
        skeleton.force_update_all_bone_transforms()
        var highest := -INF
        for i in vertices.size():
            var point := Vector3.ZERO
            for j in width:
                var weight := weights[i*width+j]
                if weight > 0.0:
                    var bind := joints[i*width+j]
                    var bone := strip.skin.get_bind_bone(bind)
                    if bone < 0:
                        bone = skeleton.find_bone(strip.skin.get_bind_name(bind))
                    point += weight * (skeleton.get_bone_global_pose(bone) * strip.skin.get_bind_pose(bind) * vertices[i])
            highest = maxf(highest, (skeleton.global_transform * point).y)
        assert(is_equal_approx(highest,.4+minf(t,0.5)*.5))
        assert(is_equal_approx(player.current_animation_length,0.5))
        assert(prop.global_position.is_equal_approx(Vector3(1.05,-.5,0)))
        print("Godot Lift ",t," actual playhead=",player.current_animation_position," rig world max Y=",highest," rig origin=",strip.global_position,
              " green prop origin=",prop.global_position," scale=",prop.global_basis.get_scale())
    var rejected := GLTFDocument.new().append_from_file("res://malformed.gltf",GLTFState.new())
    assert(rejected != OK)
    print("Expected malformed-file rejection: ", rejected)
    print("GODOT_MIXED_SKIN_PASS")
    quit()
