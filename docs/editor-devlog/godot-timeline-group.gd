extends SceneTree

func _initialize():
    var scene = Node3D.new()
    root.add_child.call_deferred(scene)
    run.call_deferred(scene)

func sample(player: AnimationPlayer, target: Node3D, y: float, description: String, z: float = 0.0, x: float = 0.0):
    player.seek(0.375, true)
    assert(is_equal_approx(target.position.x, x))
    assert(is_equal_approx(target.position.y, y))
    assert(is_equal_approx(target.position.z, z))
    print(description, " at .375: ", target.position)

func retime(animation: Animation, x: int, y: int, offset: float):
    animation.track_remove_key(x, 0)
    animation.track_remove_key(y, 1)
    animation.track_insert_key(x, offset, 0.75)
    animation.track_insert_key(y, 0.5 + offset, 1.25)

func run(scene: Node3D):
    var target = Node3D.new()
    target.name = "Target"
    target.position = Vector3(0.75, 0.25, 0)
    scene.add_child(target)
    target.owner = scene
    var player = AnimationPlayer.new()
    player.name = "Player"
    scene.add_child(player)
    player.owner = scene
    var anim = Animation.new()
    anim.length = 1.25
    anim.step = 0.25
    var x = anim.add_track(Animation.TYPE_VALUE)
    anim.track_set_path(x, "Target:position:x")
    anim.track_insert_key(x, 0.0, 0.75)
    anim.track_insert_key(x, 0.75, -0.75)
    var library = AnimationLibrary.new()
    library.add_animation("XY", anim)
    player.add_animation_library("", library)
    player.play("XY")
    sample(player, target, 0.25, "legacy X only")
    var y = anim.add_track(Animation.TYPE_VALUE)
    anim.track_set_path(y, "Target:position:y")
    anim.track_insert_key(y, 0.0, 0.25)
    anim.track_insert_key(y, 0.5, 1.25)
    sample(player, target, 1.0, "X and Y")
    anim.track_remove_key(y, 1)
    sample(player, target, 0.25, "Y key removed")
    anim.track_insert_key(y, 0.5, 1.25)
    var z = anim.add_track(Animation.TYPE_VALUE)
    anim.track_set_path(z, "Target:position:z")
    anim.track_insert_key(z, 0.0, 0.0)
    anim.track_insert_key(z, 0.75, 1.0)
    sample(player, target, 1.0, "XYZ before alignment", 0.5)
    anim.track_remove_key(z, 1)
    anim.track_insert_key(z, anim.track_get_key_time(y, 1), 1.0)
    sample(player, target, 1.0, "XYZ after alignment", 0.75)
    # Recreate the upstream timeline: pixel / zoom scale + scrolling origin,
    # then its absolute snap rounding. Use the actual AnimationPlayer to
    # sample the resulting keys; this is not a GUI injection test.
    for view in [Vector2(0, 1.25), Vector2(0.1875, 0.8125)]:
        var pixels_per_second = 320.0 / (view.y - view.x)
        var drop_x = roundf((0.68 - view.x) * pixels_per_second)
        var cursor_x = roundf((0.53 - view.x) * pixels_per_second)
        var drop_time = snappedf(drop_x / pixels_per_second + view.x, anim.step)
        var cursor_time = snappedf(cursor_x / pixels_per_second + view.x, anim.step)
        assert(is_equal_approx(drop_time, 0.75) && is_equal_approx(cursor_time, 0.5))
        anim.track_remove_key(z, 1)
        anim.track_insert_key(z, drop_time, 1.0)
        sample(player, target, 1.0, "retimed window %s: x=%s cursor=%s key=%s" % [view, drop_x, cursor_time, drop_time], 0.5)
        anim.track_remove_key(z, 1)
        anim.track_insert_key(z, 0.5, 1.0)
    anim.track_remove_key(z, 1)
    anim.track_insert_key(z, 0.75, 1.0)
    for view in [Vector2(0, 1.25), Vector2(0, 0.625)]:
        var pixels_per_second = 320.0 / (view.y - view.x)
        var pointer_x = roundf((0.29 - view.x) * pixels_per_second)
        var delta = snappedf(pointer_x / pixels_per_second + view.x, anim.step)
        assert(is_equal_approx(delta, 0.25))
        var undo = UndoRedo.new()
        undo.create_action("Move two keys")
        undo.add_do_method(func(): retime(anim, x, y, delta))
        undo.add_undo_method(func(): retime(anim, x, y, 0.0))
        undo.commit_action()
        sample(player, target, 0.75, "group window %s x=%s delta=%s" % [view,pointer_x,delta], 0.5, 0.375)
        undo.undo()
        sample(player, target, 1.0, "undo", 0.5)
        undo.redo()
        sample(player, target, 0.75, "redo", 0.5, 0.375)
        undo.undo()
        undo.free()
    retime(anim, x, y, 0.25)
    var packed = PackedScene.new()
    assert(packed.pack(scene) == OK)
    assert(ResourceSaver.save(packed, "user://timeline_group.tscn") == OK)
    var reopened = ResourceLoader.load("user://timeline_group.tscn", "", ResourceLoader.CACHE_MODE_IGNORE).instantiate()
    root.add_child(reopened)
    var p = reopened.get_node("Player")
    assert(is_equal_approx(p.get_animation("XY").length, 1.25))
    p.play("XY")
    sample(p, reopened.get_node("Target"), 0.75, "group reopen", 0.5, 0.375)
    quit()
