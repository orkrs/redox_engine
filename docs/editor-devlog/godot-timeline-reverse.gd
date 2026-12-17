extends SceneTree

func _initialize():
    run.call_deferred()

func check(player: AnimationPlayer, target: Node3D, time: float):
    assert(is_equal_approx(player.current_animation_position, time))
    assert(is_equal_approx(target.position.y, time - .50))
    assert(is_equal_approx(target.position.z, .25))

# Manual processing for deterministic time; only advance on an active playback tick.
func tick(player: AnimationPlayer, delta: float):
    if player.is_playing():
        player.advance(delta)

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var target := Node3D.new()
    target.name = "Target"
    target.position = Vector3(0, 0, .25)
    scene.add_child(target)
    var player := AnimationPlayer.new()
    scene.add_child(player)
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    var clip := Animation.new()
    clip.length = 1.0
    var x := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(x, "Target:position:x")
    clip.track_set_interpolation_type(x, Animation.INTERPOLATION_NEAREST)
    clip.track_insert_key(x, .25, -.75)
    clip.track_insert_key(x, .50, .75)
    clip.track_insert_key(x, .75, -.75)
    var y := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(y, "Target:position:y")
    clip.track_insert_key(y, 0.0, -.50)
    clip.track_insert_key(y, 1.0, .50)
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(player.add_animation_library("", library) == OK)
    player.play_backwards("Clip")
    player.advance(0)
    check(player, target, 1.0)
    player.advance(.25)
    check(player, target, .75)
    player.pause()
    assert(not player.is_playing())
    tick(player, .25)
    check(player, target, .75)
    player.play_backwards("Clip")
    for t in [.625, .50, .375]:
        player.advance(.125)
        check(player, target, t)
        assert(is_equal_approx(target.position.x, .75 if t >= .50 else -.75))
        assert(is_equal_approx(clip.value_track_interpolate(x, t, true), -.75 if t > .50 else .75))
        print("Godot reverse @", t, " actual X=", target.position.x,
            " Nearest forward=", clip.value_track_interpolate(x, t, false),
            " backward=", clip.value_track_interpolate(x, t, true), " Linear Y=", target.position.y)
    player.seek(.625, true)
    player.pause()
    assert(not player.is_playing())
    tick(player, .125)
    check(player, target, .625)
    player.play_backwards("Clip")
    player.advance(1.0)
    assert(is_equal_approx(player.current_animation_position, 0.0))
    assert(not player.is_playing())
    player.stop()
    clip.loop_mode = Animation.LOOP_LINEAR
    player.play_backwards("Clip")
    player.advance(0)
    check(player, target, 0.0)
    print("Godot loop: zero-delta update normalizes backwards start from duration to position 0")
    player.advance(1.125)
    check(player, target, .875)
    print("Godot Linear reverse: pause/resume, seek/pause, stop at zero, overshoot loop -> .875 PASS")
    quit()
