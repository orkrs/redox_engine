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

func select_centers(clip: Animation, tracks: Array[int], visible: Vector2, box: Rect2):
    # Numeric model of the matched case, not an injection into the Godot GUI.
    var picked: Array[Vector2i] = []
    for lane in range(tracks.size()):
        var track = tracks[lane]
        for key in range(clip.track_get_key_count(track)):
            var t = clip.track_get_key_time(track, key)
            if t < visible.x or t > visible.y:
                continue
            var point = Vector2((t-visible.x) * 320.0/(visible.y-visible.x), 30.0 + lane*24.0)
            if box.has_point(point):
                picked.append(Vector2i(track, key))
    return picked

func retime(animation: Animation, x: int, y: int, offset: float):
    animation.track_remove_key(x, 0)
    animation.track_remove_key(y, 1)
    animation.track_insert_key(x, offset, 0.75)
    animation.track_insert_key(y, 0.5 + offset, 1.25)

func paste(clip: Animation, keys: Array, anchor: float):
    for key in keys:
        clip.track_insert_key(key[0], anchor + key[1], key[2])

func erase_paste(clip: Animation, keys: Array, anchor: float):
    for key in keys:
        clip.track_remove_key_at_time(key[0], anchor + key[1])

func pose_at_end(player: AnimationPlayer, target: Node3D, wanted: Vector3, label: String):
    player.seek(1.0, true)
    assert(target.position.is_equal_approx(wanted))
    print(label, " at 1.0: ", target.position)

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
    retime(anim, x, y, 0.0)
    var tracks: Array[int] = [x, y, z]
    var visible = Vector2(0.1875, 0.8125)
    var replace = select_centers(anim, tracks, visible, Rect2(-20, 20, 339, 44))
    assert(replace == [Vector2i(x,1), Vector2i(y,1)])
    var added = select_centers(anim, tracks, visible, Rect2(-20, 66, 339, 28))
    assert(added == [Vector2i(z,1)])
    replace.append_array(added)
    print("clipped 2x replace + add (track, key): ", replace)
    var zeros = select_centers(anim, tracks, Vector2(0,1.25), Rect2(-5, 20, 37, 44))
    assert(zeros == [Vector2i(x,0), Vector2i(y,0)])
    for key in zeros:
        var value = anim.track_get_key_value(key.x, key.y)
        var time = anim.track_get_key_time(key.x, key.y)
        anim.track_remove_key(key.x, key.y)
        anim.track_insert_key(key.x, time + 0.25, value)
    sample(player, target, 0.75, "marquee-selected first keys +.25", 0.5, 0.375)
    var keys: Array = []
    for key in [Vector2i(z,0), Vector2i(x,0), Vector2i(y,1)]:
        keys.append([key.x, anim.track_get_key_time(key.x, key.y), anim.track_get_key_value(key.x, key.y)])
    assert(keys[0][1] == 0.0 && keys[1][1] == 0.25 && keys[2][1] == 0.5)
    pose_at_end(player, target, Vector3(-0.75,1.25,1), "before paste")
    var anchor = 0.625
    var u = UndoRedo.new()
    u.create_action("Paste XYZ keys")
    u.add_do_method(func(): paste(anim, keys, anchor))
    u.add_undo_method(func(): erase_paste(anim, keys, anchor))
    u.commit_action()
    for key in keys:
        assert(anim.track_find_key(key[0], anchor + key[1], Animation.FIND_MODE_EXACT) >= 0)
    print("playhead paste: Z=.625 X=.875 Y=1.125, grid=", anim.step)
    pose_at_end(player, target, Vector3(0.75,1.25,1), "paste")
    u.undo()
    pose_at_end(player, target, Vector3(-0.75,1.25,1), "undo")
    u.redo()
    pose_at_end(player, target, Vector3(0.75,1.25,1), "redo")
    u.free()

    # Match the separate Godot context-position code path at snap .25.
    var example = anim.duplicate(true)
    var context_anchor = snappedf(anchor, anim.step)
    assert(context_anchor == 0.75)
    var old_z = example.track_find_key(z, context_anchor, Animation.FIND_MODE_EXACT)
    assert(example.track_get_key_value(z, old_z) == 1.0)
    paste(example, keys, context_anchor)
    assert(example.track_get_key_count(z) == anim.track_get_key_count(z))
    var new_z = example.track_find_key(z, context_anchor, Animation.FIND_MODE_EXACT)
    assert(example.track_get_key_value(z, new_z) == 0.0)
    print("Godot API overwrite at context-style snapped .75: Z 1 -> 0")
    var removal = UndoRedo.new()
    var removed: Array = [[x, 0.875, 0.75], [y, 1.125, 1.25]]
    removal.create_action("Delete selected keys")
    removal.add_do_method(func(): erase_paste(anim, removed, 0.0))
    removal.add_undo_method(func(): paste(anim, removed, 0.0))
    removal.commit_action()
    assert(keys.size() == 3)
    pose_at_end(player, target, Vector3(-0.75,1.25,1), "delete")
    removal.undo()
    pose_at_end(player, target, Vector3(0.75,1.25,1), "delete undo")
    removal.redo()
    pose_at_end(player, target, Vector3(-0.75,1.25,1), "delete redo")
    removal.free()
    paste(anim, keys, 0.375)
    for key in keys:
        var index = anim.track_find_key(key[0], 0.375 + key[1], Animation.FIND_MODE_EXACT)
        assert(index >= 0 && anim.track_get_key_value(key[0], index) == key[2])
    print("prior XYZ buffer repaste after Delete: Z=.375, X=.625, Y=.875")
    erase_paste(anim, keys, 0.375)

    var cut_undo = UndoRedo.new()
    var cut_origin = 0.25
    var buffer_cut: Array = []
    for key in [Vector2(x, 0.25), Vector2(y, 0.5)]:
        var channel = int(key.x)
        var idx = anim.track_find_key(channel, key.y, Animation.FIND_MODE_EXACT)
        assert(idx >= 0)
        buffer_cut.append([channel, key.y - cut_origin, anim.track_get_key_value(channel, idx)])
    cut_undo.create_action("Cut selected keys")
    cut_undo.add_do_method(func(): erase_paste(anim, buffer_cut, cut_origin))
    cut_undo.add_undo_method(func(): paste(anim, buffer_cut, cut_origin))
    cut_undo.commit_action()
    pose_at_end(player, target, Vector3(-0.75,0.25,1), "cut")
    cut_undo.undo()
    pose_at_end(player, target, Vector3(-0.75,1.25,1), "cut undo")
    cut_undo.redo()
    pose_at_end(player, target, Vector3(-0.75,0.25,1), "cut redo")
    cut_undo.free()
    paste(anim, buffer_cut, 0.625)
    assert(anim.track_find_key(x, 0.625, Animation.FIND_MODE_EXACT) >= 0)
    assert(anim.track_find_key(y, 0.875, Animation.FIND_MODE_EXACT) >= 0)
    print("cut buffer: X=.625, Y=.875 after paste")
    pose_at_end(player, target, Vector3(-0.75,1.25,1), "paste cut")
    var packed = PackedScene.new()
    assert(packed.pack(scene) == OK)
    assert(ResourceSaver.save(packed, "user://timeline_cut_delete.tscn") == OK)
    var reopened = ResourceLoader.load("user://timeline_cut_delete.tscn", "", ResourceLoader.CACHE_MODE_IGNORE).instantiate()
    root.add_child(reopened)
    var p = reopened.get_node("Player")
    assert(is_equal_approx(p.get_animation("XY").length, 1.25))
    p.play("XY")
    pose_at_end(p, reopened.get_node("Target"), Vector3(-0.75,1.25,1), "cut/delete reopen")
    quit()
