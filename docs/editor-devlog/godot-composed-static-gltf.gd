extends SceneTree

func _initialize():
    run.call_deferred()

func player_for(scene: Node3D, path: String, duration: float, keys: Array) -> AnimationPlayer:
    var player := AnimationPlayer.new()
    scene.add_child(player)
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    var clip := Animation.new()
    clip.length = duration
    var track := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(track, NodePath(path))
    for key in keys:
        clip.track_insert_key(track, key[0], key[1])
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(player.add_animation_library("", library) == OK)
    player.play("Clip")
    return player

func trs(pos: Vector3, basis: Basis, size: Vector3) -> Transform3D:
    return Transform3D(basis.scaled_local(size), pos)

func check_parts(root_node: Node3D, actor_transform: Transform3D, label: String):
    var nodes := ["primary-red", "standalone-blue", "shared-red-child"]
    var locals := [
        trs(Vector3(-.5, -.75, 0), Basis.IDENTITY, Vector3(.5, .5, .5)),
        trs(Vector3(-1.4, .75, 0), Basis.IDENTITY, Vector3(.5, .5, .5)),
        trs(Vector3(1.3, .75, 0), Basis.IDENTITY, Vector3(.375, .375, .375)),
    ]
    var centers: Array[Vector3] = []
    for i in range(nodes.size()):
        var part := root_node.find_child(nodes[i], true, false) as MeshInstance3D
        assert(part != null, "missing glTF mesh node " + nodes[i])
        assert(part.mesh.get_surface_count() == 1)
        assert(part.global_transform.is_equal_approx(actor_transform * locals[i]),
            "%s: wrong basis/origin %s" % [nodes[i], part.global_transform])
        centers.append(part.global_position)
    print(label, " three glTF mesh origins=", centers)

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var actor := Node3D.new()
    actor.name = "Actor"
    scene.add_child(actor)
    actor.position = Vector3(.25, -.125, 0)
    var base := Node3D.new()
    base.name = "Base"
    actor.add_child(base)
    base.quaternion = Quaternion(Vector3.RIGHT, PI / 6.0)
    var yaw := Node3D.new()
    yaw.name = "Yaw"
    base.add_child(yaw)
    yaw.scale = Vector3(.875, .75, .5)
    var doc := GLTFDocument.new()
    var state := GLTFState.new()
    assert(doc.append_from_file("res://composed.gltf", state) == OK)
    var imported := doc.generate_scene(state) as Node3D
    assert(imported != null)
    yaw.add_child(imported)
    var rx := Basis(Quaternion(Vector3.RIGHT, PI / 6.0))
    check_parts(imported, trs(Vector3(.25, -.125, 0), rx, Vector3(.875, .75, .5)), "base")
    var translation := player_for(scene, "Actor:position:x", 1.5, [[0.0, 0.0], [.375, .1875], [1.0, .5]])
    var sp := player_for(scene, "Actor/Base/Yaw:scale:x", .5, [[0.0, .5], [.5, 2.0]])
    var rp := player_for(scene, "Actor/Base/Yaw:rotation:y", .75, [[0.0, 0.0], [.75, PI/2.0]])
    translation.seek(.375, true)
    sp.seek(translation.current_animation_position, true)
    rp.seek(translation.current_animation_position, true)
    assert(yaw.scale.is_equal_approx(Vector3(1.625, .75, .5)))
    var pose_basis := rx * Basis(Quaternion(Vector3.UP, PI/4.0))
    check_parts(imported, trs(Vector3(.1875, -.125, 0), pose_basis, Vector3(1.625, .75, .5)), "posed .375")
    print("Godot GLTFDocument real imported node/parent matrices, composed authored .375 PASS")
    quit()
