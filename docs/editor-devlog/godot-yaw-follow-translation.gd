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

# Test controller models the opt-in rule with real Godot players; no native UI claim.
func sample(player: AnimationPlayer, source: AnimationPlayer, follow: bool, manual: float, expected: float):
    var requested := source.current_animation_position if follow and source else manual
    player.seek(clampf(requested, 0.0, player.current_animation_length), true)
    assert(is_equal_approx(player.current_animation_position, expected))

func check(node: Node3D, times: Vector2, scale_x: float, local_z: Vector3):
    assert(node.scale.is_equal_approx(Vector3(scale_x, .75, .5)))
    var z := node.global_basis.orthonormalized().z
    assert(z.is_equal_approx(local_z), "local Z was %s, expected %s" % [z, local_z])
    print("scale/yaw times=", times, " scale=", node.scale, " global local-Z=", z)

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
    var translation := player_for(scene, "Actor:position:x", 1.5, 1.0, .25, .75)
    var sp := player_for(scene, "Actor/Base/Yaw:scale:x", .5, .5, .5, 2)
    var rp := player_for(scene, "Actor/Base/Yaw:rotation:y", .75, .75, 0.0, PI)
    var manual_z := (Quaternion(Vector3.RIGHT, PI/6.0) * Quaternion(Vector3.UP, PI/3.0)) * Vector3.BACK
    translation.seek(.375, true)
    assert(is_equal_approx(actor.position.x, .4375))
    sample(sp, translation, false, .125, .125)
    sample(rp, translation, false, .25, .25)
    check(yaw, Vector2(.125, .25), .875, manual_z)
    sample(sp, translation, true, .125, .375)
    sample(rp, translation, true, .25, .375)
    check(yaw, Vector2(.375, .375), 1.625, Vector3.RIGHT)
    translation.advance(.5)
    assert(is_equal_approx(translation.current_animation_position, .875))
    assert(is_equal_approx(actor.position.x, .6875))
    sample(sp, translation, true, .125, .5)
    sample(rp, translation, true, .25, .75)
    check(yaw, Vector2(.5, .75), 2.0, Vector3(0, .5, -sqrt(.75)))
    sample(sp, translation, false, .125, .125)
    sample(rp, translation, false, .25, .25)
    check(yaw, Vector2(.125, .25), .875, manual_z)
    sample(sp, null, true, .125, .125)
    sample(rp, null, true, .25, .25)
    check(yaw, Vector2(.125, .25), .875, manual_z)
    translation.seek(.375, true)
    sample(sp, translation, true, .125, .375)
    sample(rp, translation, true, .25, .375)
    check(yaw, Vector2(.375, .375), 1.625, Vector3.RIGHT)
    print("Godot numerical model: one actor, lengths 1.5/.5/.75 and independent fallbacks PASS")
    quit()
