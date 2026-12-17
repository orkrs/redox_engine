extends SceneTree

func _initialize():
    run.call_deferred()

func make_actor(scene: Node3D, actor_name: String, base: Vector3) -> Node3D:
    var actor := Node3D.new()
    actor.name = actor_name
    actor.position = base
    actor.set_meta("identity", actor_name + "_id") # fixture identity, not a Godot entity GUID
    scene.add_child(actor)
    actor.owner = scene
    var player := AnimationPlayer.new()
    player.name = "Player"
    actor.add_child(player)
    player.owner = scene
    return actor

func pose(player: AnimationPlayer, wanted: Vector3):
    player.play("Clip")
    player.seek(0.5, true)
    assert(player.get_parent().position.is_equal_approx(wanted))

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var a := make_actor(scene, "Source", Vector3(0.5, 0.6, 0.0))
    var b := make_actor(scene, "Target", Vector3(-0.5, -0.6, 0.0))
    var pa := a.get_node("Player") as AnimationPlayer
    var pb := b.get_node("Player") as AnimationPlayer
    var clip := Animation.new()
    clip.length = 1.25
    var x := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(x, ".:position:x")
    clip.track_insert_key(x, 0.0, -0.5)
    clip.track_insert_key(x, 1.0, 0.5)
    var z := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(z, ".:position:z")
    clip.track_insert_key(z, 0.5, 0.25)
    var source := AnimationLibrary.new()
    source.add_animation("Clip", clip)
    assert(pa.add_animation_library("", source) == OK)
    var copied := clip.duplicate(true) as Animation
    assert(copied.get_instance_id() != clip.get_instance_id())
    var target := AnimationLibrary.new()
    assert(target.add_animation("Clip", copied) == OK)
    var history := UndoRedo.new()
    history.create_action("Independent copy")
    history.add_do_method(pb.add_animation_library.bind("", target))
    history.add_undo_method(pb.remove_animation_library.bind(""))
    history.commit_action()
    assert(pb.get_animation("Clip") == copied)
    assert(history.undo())
    assert(not pb.has_animation("Clip") and pa.has_animation("Clip"))
    assert(history.redo())
    assert(pb.get_animation("Clip") == copied)
    history.free()

    pose(pa, Vector3(0, 0.6, 0.25))
    pose(pb, Vector3(0, -0.6, 0.25))
    copied.track_remove_key(x, 1)
    assert(clip.track_get_key_count(x) == 2)
    clip.track_remove_key(x, 0)
    assert(copied.track_get_key_time(x, 0) == 0.0)
    pose(pa, Vector3(0.5, 0.6, 0.25))
    pose(pb, Vector3(-0.5, -0.6, 0.25))
    pa.stop()
    pb.stop()
    # AnimationPlayer updates Node properties directly. Restore known authored bases before packing.
    a.position = Vector3(0.5, 0.6, 0.0)
    b.position = Vector3(-0.5, -0.6, 0.0)
    var packed := PackedScene.new()
    assert(packed.pack(scene) == OK)
    assert(ResourceSaver.save(packed, "user://clip-copy.tscn") == OK)
    var reopened := (ResourceLoader.load("user://clip-copy.tscn", "", ResourceLoader.CACHE_MODE_IGNORE) as PackedScene).instantiate()
    root.add_child(reopened)
    var ra := reopened.get_node("Source") as Node3D
    var rb := reopened.get_node("Target") as Node3D
    assert(ra.get_meta("identity") == "Source_id" and rb.get_meta("identity") == "Target_id")
    assert(ra.position == Vector3(0.5, 0.6, 0.0) and rb.position == Vector3(-0.5, -0.6, 0.0))
    pose(ra.get_node("Player"), Vector3(0.5, 0.6, 0.25))
    pose(rb.get_node("Player"), Vector3(-0.5, -0.6, 0.25))
    print("Godot clip copy: distinct resource, destination-only Undo/Redo, reopened t=.5 source=", ra.position, " target=", rb.position, " PASS")
    quit()
