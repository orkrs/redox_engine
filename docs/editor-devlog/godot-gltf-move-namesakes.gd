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

func check_file(path: String, expected_y: float, expected_pixel: Color):
    var scene := imported(path)
    var clip := player(scene)
    clip.play("Lift")
    clip.seek(.75,true)
    check(scene,expected_y)
    var mesh := scene.find_child("Strip",true,false) as MeshInstance3D
    var material := mesh.mesh.surface_get_material(0) as BaseMaterial3D
    var image := material.albedo_texture.get_image()
    var pixel := image.get_pixel(0,0)
    assert(pixel.is_equal_approx(expected_pixel))
    print(path,": Mover Y=",expected_y,", albedo texel=",pixel)

func run():
    check_file("res://source/actor.gltf", .75, Color(1,1,1,1))
    check_file("res://target/actor.gltf", .75, Color(1,1,1,1))
    check_file("res://target/peer.gltf", .375, Color8(120,20,20,255))
    print("GODOT_MOVE_NAMESAKES_PASS")
    quit()
