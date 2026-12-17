extends SceneTree

func _initialize():
    run.call_deferred()

# Model the incoming selected key identities; Godot's editor UI is not driven here.
# Times come from actual Animation tracks, then Godot's real section API plays them.
func selected_span(clip: Animation, keys: Array) -> Vector2:
    var start := INF
    var end := -INF
    for key in keys:
        var time := clip.track_get_key_time(key.x, key.y)
        start = minf(start, time)
        end = maxf(end, time)
    return Vector2(start, end) if start < end else Vector2.ZERO

func assert_pose(player: AnimationPlayer, target: Node3D, time: float, pose: Vector3):
    assert(is_equal_approx(player.current_animation_position, time))
    assert(target.position.is_equal_approx(pose))
    print("position=", time, " pose=", target.position)

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var target := Node3D.new()
    target.name = "Target"
    scene.add_child(target)
    var player := AnimationPlayer.new()
    scene.add_child(player)
    player.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    var clip := Animation.new()
    clip.length = 1.0
    var keys := [
        [[.25, -.5], [.75, .5], [.875, .75]],
        [[.25, -.25], [.5, 0], [.75, .25]],
        [[.625, .25], [.75, .5]],
    ]
    for axis in range(3):
        var track := clip.add_track(Animation.TYPE_VALUE)
        clip.track_set_path(track, NodePath("Target:position:" + "xyz"[axis]))
        clip.track_set_interpolation_loop_wrap(track, false)
        for key in keys[axis]:
            clip.track_insert_key(track, key[0], key[1])
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(player.add_animation_library("", library) == OK)
    var a := Vector2i(0, 0)
    var b := Vector2i(1, 0)
    var c := Vector2i(2, 1)
    assert(selected_span(clip, []) == Vector2.ZERO)
    assert(selected_span(clip, [a]) == Vector2.ZERO)
    assert(selected_span(clip, [a, b]) == Vector2.ZERO)
    var range_from_keys := selected_span(clip, [a, b, c])
    assert(range_from_keys == Vector2(.25, .75))
    clip.loop_mode = Animation.LOOP_LINEAR
    player.play_section_backwards("Clip", range_from_keys.x, range_from_keys.y)
    player.seek(.375, true)
    assert_pose(player, target, .375, Vector3(-.25, -.125, .25))
    player.advance(.25)
    assert_pose(player, target, .625, Vector3(.25, .125, .25))
    player.play_section("Clip", range_from_keys.x, range_from_keys.y)
    player.seek(.625, true)
    player.advance(.25)
    assert_pose(player, target, .375, Vector3(-.25, -.125, .25))
    assert(clip.length == 1.0 and clip.track_get_key_time(0, 2) == .875)
    print("Godot selected-span model [.25,.75], actual reverse/forward sections .625/.375 PASS")
    quit()
