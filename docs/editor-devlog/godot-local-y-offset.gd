extends SceneTree

func _initialize():
    run.call_deferred()

func player_for(scene: Node3D, path: String, duration: float, key_end: float, a: float, b: float) -> AnimationPlayer:
    var player := AnimationPlayer.new()
    scene.add_child(player)
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    var clip := Animation.new()
    clip.length = duration
    var track := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(track, NodePath(path))
    clip.track_insert_key(track, 0.0, a)
    clip.track_insert_key(track, key_end, b)
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(player.add_animation_library("", library) == OK)
    player.play("Clip")
    return player

func check(actor: Node3D, yaw: Node3D, want: Vector3):
    assert(actor.position.is_equal_approx(Vector3(.375, .125, 0)))
    assert(yaw.scale.is_equal_approx(Vector3(1.25, .75, .5)))
    var forward := yaw.global_basis.orthonormalized().z
    assert(forward.is_equal_approx(want), "local Z was %s, expected %s" % [forward, want])
    print("position=", actor.position, " scale=", yaw.scale, " global local-Z=", forward)

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var actor := Node3D.new()
    actor.name = "Actor"
    scene.add_child(actor)
    actor.position = Vector3(-.25, .125, 0)
    var base := Node3D.new()
    base.name = "Base"
    actor.add_child(base)
    base.quaternion = Quaternion(Vector3.RIGHT, PI / 6.0)
    var yaw := Node3D.new()
    yaw.name = "Yaw"
    base.add_child(yaw)
    yaw.scale = Vector3(.875, .75, .5)
    var translation := player_for(scene, "Actor:position:x", 1.0, 1.0, .25, .75)
    var scale_preview := player_for(scene, "Actor/Base/Yaw:scale:x", .5, .5, .5, 2)
    var yaw_preview := player_for(scene, "Actor/Base/Yaw:rotation:y", 1.0, .75, 0.0, PI / 2.0)
    translation.seek(.25, true)
    scale_preview.seek(.25, true)
    yaw_preview.seek(.375, true)
    var before := Quaternion(Vector3.RIGHT, PI / 6.0) * Quaternion(Vector3.UP, PI / 4.0)
    check(actor, yaw, before * Vector3.BACK)
    var clip := yaw_preview.get_animation("Clip")
    var history := UndoRedo.new()
    history.create_action("Edit local yaw offset")
    history.add_do_method(clip.track_set_key_value.bind(0, 1, PI))
    history.add_undo_method(clip.track_set_key_value.bind(0, 1, PI / 2.0))
    history.commit_action()
    yaw_preview.seek(.375, true)
    check(actor, yaw, Vector3.RIGHT)
    var wrong := Quaternion(Vector3.UP, PI / 2.0) * Quaternion(Vector3.RIGHT, PI / 6.0)
    assert(not (wrong * Vector3.BACK).is_equal_approx(Vector3.RIGHT))
    assert(history.undo())
    yaw_preview.seek(.375, true)
    check(actor, yaw, before * Vector3.BACK)
    assert(history.redo())
    yaw_preview.seek(.375, true)
    check(actor, yaw, Vector3.RIGHT)
    history.free()
    print("Godot noncommuting base Rx30 and authored local Ry pose, independent samples and Undo/Redo PASS")
    quit()
