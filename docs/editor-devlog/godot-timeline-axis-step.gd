extends SceneTree

func _initialize():
    run.call_deferred()

func check(player: AnimationPlayer, target: Node3D, t: float, wanted: Vector3):
    player.seek(t, true)
    assert(target.position.is_equal_approx(wanted), "At %s expected %s, got %s" % [t, wanted, target.position])

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var target := Node3D.new()
    target.name = "Target"
    target.position = Vector3(0, 0, .25)
    scene.add_child(target)
    target.owner = scene
    var player := AnimationPlayer.new()
    player.name = "Player"
    scene.add_child(player)
    player.owner = scene
    var clip := Animation.new()
    clip.length = 1.0
    var x := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(x, "Target:position:x")
    clip.track_insert_key(x, .25, -.75)
    clip.track_insert_key(x, .50, .75)
    clip.track_insert_key(x, .75, -.75)
    var y := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(y, "Target:position:y")
    clip.track_insert_key(y, .25, -.25)
    clip.track_insert_key(y, .75, .25)
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(player.add_animation_library("", library) == OK)
    player.play("Clip")
    check(player, target, .49, Vector3(.69, -.01, .25))
    var history := UndoRedo.new()
    history.create_action("Nearest")
    history.add_do_method(clip.track_set_interpolation_type.bind(x, Animation.INTERPOLATION_NEAREST))
    history.add_undo_method(clip.track_set_interpolation_type.bind(x, Animation.INTERPOLATION_LINEAR))
    history.commit_action()
    check(player, target, .49, Vector3(-.75, -.01, .25))
    check(player, target, .50, Vector3(.75, 0, .25))
    check(player, target, .51, Vector3(.75, .01, .25))
    assert(history.undo())
    check(player, target, .49, Vector3(.69, -.01, .25))
    assert(history.redo())
    check(player, target, .49, Vector3(-.75, -.01, .25))
    history.free()
    player.stop()
    target.position = Vector3(0, 0, .25)
    var packed := PackedScene.new()
    assert(packed.pack(scene) == OK)
    assert(ResourceSaver.save(packed, "user://step-clip.tscn") == OK)
    var reopened := (ResourceLoader.load("user://step-clip.tscn", "", ResourceLoader.CACHE_MODE_IGNORE) as PackedScene).instantiate()
    root.add_child(reopened)
    var copied := reopened.get_node("Player") as AnimationPlayer
    var copied_target := reopened.get_node("Target") as Node3D
    copied.play("Clip")
    check(copied, copied_target, .49, Vector3(-.75, -.01, .25))
    check(copied, copied_target, .50, Vector3(.75, 0, .25))
    check(copied, copied_target, .51, Vector3(.75, .01, .25))
    print("Godot Step/Nearest boundary .49/.50/.51 X=-.75/.75/.75, Y=-.01/0/.01; independent axis, undo and reopen PASS")
    quit()
