extends SceneTree

func _initialize():
    run.call_deferred()

func check(player: AnimationPlayer, target: Node3D, time: float):
    assert(is_equal_approx(player.current_animation_position, time))
    assert(target.position.is_equal_approx(Vector3(-.75 + 1.5*time, -.5 + time, .25)))
    print("position=", time, " pose=", target.position)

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
    clip.track_insert_key(x, 0.0, -.75)
    clip.track_insert_key(x, 1.0, .75)
    var y := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(y, "Target:position:y")
    clip.track_insert_key(y, 0.0, -.50)
    clip.track_insert_key(y, 1.0, .50)
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(player.add_animation_library("", library) == OK)
    player.speed_scale = .5
    player.play("Clip")
    tick(player, .25)
    check(player, target, .125)
    player.speed_scale = 2.0
    check(player, target, .125)
    tick(player, .25)
    check(player, target, .625)
    player.pause()
    player.speed_scale = 1.0
    tick(player, .25)
    check(player, target, .625)
    player.play_backwards("Clip")
    tick(player, .25)
    check(player, target, .375)
    player.speed_scale = .5
    tick(player, .25)
    check(player, target, .25)
    player.speed_scale = 2.0
    player.seek(.125, true)
    player.pause()
    tick(player, .25)
    check(player, target, .125)
    clip.loop_mode = Animation.LOOP_LINEAR
    player.play_backwards("Clip")
    tick(player, .125)
    check(player, target, .875)
    player.play("Clip")
    player.speed_scale = 1.0
    tick(player, .25)
    check(player, target, .125)
    print("Godot Linear preview speed .5/1/2, live switch, pause, reverse, seek and both loop overshoots PASS")
    quit()
