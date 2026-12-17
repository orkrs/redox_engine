extends SceneTree

func _initialize():
    var scene = Node3D.new()
    root.add_child.call_deferred(scene)
    run.call_deferred(scene)

func check(player: AnimationPlayer, target: Node3D, time: float, x: float, label: String):
    assert(is_equal_approx(player.current_animation_position, time))
    assert(is_equal_approx(target.position.x, x))
    print(label, ": time=", player.current_animation_position, " X=", target.position.x)

func run(scene: Node3D):
    var target = Node3D.new()
    target.name = "Target"
    scene.add_child(target)
    target.owner = scene
    var player = AnimationPlayer.new()
    player.name = "Player"
    scene.add_child(player)
    player.owner = scene
    var anim = Animation.new()
    anim.length = 1.25
    var i = anim.add_track(Animation.TYPE_VALUE)
    anim.track_set_path(i, "Target:position:x")
    anim.track_insert_key(i, 0.0, 0.75)
    anim.track_insert_key(i, 0.75, -0.75)
    var library = AnimationLibrary.new()
    library.add_animation("X", anim)
    player.add_animation_library("", library)
    player.play("X")
    player.advance(0.125)
    check(player, target, 0.125, 0.5, "advance")
    player.pause()
    await process_frame
    await process_frame
    check(player, target, 0.125, 0.5, "pause")
    player.play("X")
    player.advance(1.0)
    check(player, target, 1.125, -0.75, "tail")
    player.advance(0.25)
    check(player, target, 1.25, -0.75, "end")
    assert(not player.is_playing())
    anim.loop_mode = Animation.LOOP_LINEAR
    player.stop()
    player.play("X")
    player.advance(1.125)
    player.advance(0.25)
    check(player, target, 0.125, 0.5, "wrap")
    player.stop()
    var packed = PackedScene.new()
    assert(packed.pack(scene) == OK)
    assert(ResourceSaver.save(packed, "user://x_duration.tscn") == OK)
    var reopened = ResourceLoader.load("user://x_duration.tscn", "", ResourceLoader.CACHE_MODE_IGNORE).instantiate()
    root.add_child(reopened)
    var p = reopened.get_node("Player")
    assert(is_equal_approx(p.get_animation("X").length, 1.25))
    p.play("X")
    p.advance(0.125)
    check(p, reopened.get_node("Target"), 0.125, 0.5, "reopen")
    quit()
