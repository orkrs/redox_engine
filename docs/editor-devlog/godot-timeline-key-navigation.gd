extends SceneTree

func _initialize():
    run.call_deferred()

# Model AnimationPlayerEditor::go_to_nearest_keyframe for all tracks.
# Actual Animation::track_find_key and AnimationPlayer::seek run in Godot;
# this is not editor UI automation and omits the GUI's node/Bezier filtering.
func move_to_key(player: AnimationPlayer, backwards: bool) -> float:
    var clip := player.get_animation("Clip")
    var current := player.current_animation_position
    var epsilon := maxf(.00002, current*.00002)
    var query := current + (-epsilon if backwards else epsilon)
    var result := 0.0 if backwards else clip.length
    for track in range(clip.get_track_count()):
        var key := clip.track_find_key(track, query, Animation.FIND_MODE_NEAREST, false, not backwards)
        if key == -1:
            continue
        var candidate := clip.track_get_key_time(track, key)
        result = maxf(result, candidate) if backwards else minf(result, candidate)
    player.seek(result, true)
    return player.current_animation_position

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
    var values := [
        [[.125, -.75], [.375, .75]],
        [[.375, -.50], [.875, .50]],
        [[.625, .25], [.875, .50]],
    ]
    for axis in range(3):
        var track := clip.add_track(Animation.TYPE_VALUE)
        clip.track_set_path(track, NodePath("Target:position:" + "xyz"[axis]))
        for key in values[axis]:
            clip.track_insert_key(track, key[0], key[1])
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(player.add_animation_library("", library) == OK)
    player.play("Clip")
    player.pause()
    var t := move_to_key(player, false)
    assert(t == .125 and target.position.is_equal_approx(Vector3(-.75, -.5, .25)))
    t = move_to_key(player, false)
    assert(t == .375 and target.position.is_equal_approx(Vector3(.75, -.5, .25)))
    t = move_to_key(player, false)
    assert(t == .625 and target.position.is_equal_approx(Vector3(.75, 0, .25)))
    assert(move_to_key(player, true) == .375)
    assert(move_to_key(player, true) == .125)
    assert(move_to_key(player, true) == 0.0)
    player.seek(.625, true)
    t = move_to_key(player, false)
    assert(t == .875 and target.position.is_equal_approx(Vector3(.75, .5, .5)))
    assert(move_to_key(player, false) == 1.0)
    print("Godot navigation model: .125/.375/.625/.875, duplicate times skipped; exhausted Prev/Next seek 0/1 (RedOx stays at cursor). PASS")
    quit()
