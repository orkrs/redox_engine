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

# This models RedOx's opt-in controller, using actual Godot player position and seek.
func sample(scale_player: AnimationPlayer, target: Node3D, manual: float, translation: AnimationPlayer, follow: bool, time: float, value: float):
    var requested := translation.current_animation_position if follow and translation else manual
    scale_player.seek(clampf(requested, 0.0, scale_player.current_animation_length), true)
    assert(is_equal_approx(scale_player.current_animation_position, time))
    assert(target.scale.is_equal_approx(Vector3(value, .75, .5)))
    print("scale time=", time, " pose=", target.scale, " position=", target.position)

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var target := Node3D.new()
    target.name = "Target"
    scene.add_child(target)
    target.position = Vector3(-.25, .125, 0)
    target.scale = Vector3(1, .75, .5)
    var translation := player_for(scene, "Target:position:x", 1.5, 1.0, .25, .75)
    var scale_player := player_for(scene, "Target:scale:x", .5, .5, .5, 2)
    translation.seek(.375, true)
    assert(is_equal_approx(target.position.x, .4375))
    sample(scale_player, target, .125, translation, false, .125, .875)
    sample(scale_player, target, .125, translation, true, .375, 1.625)
    translation.advance(.5)
    assert(is_equal_approx(translation.current_animation_position, .875))
    assert(is_equal_approx(target.position.x, .6875))
    sample(scale_player, target, .125, translation, true, .5, 2)
    sample(scale_player, target, .125, translation, false, .125, .875)
    sample(scale_player, target, .125, null, true, .125, .875)
    translation.seek(.375, true)
    sample(scale_player, target, .125, translation, true, .375, 1.625)
    print("Godot numerical model, unequal lengths .5/1.5 and paired Scale X/Translation poses PASS")
    quit()
