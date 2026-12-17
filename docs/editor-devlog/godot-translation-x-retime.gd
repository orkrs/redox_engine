extends SceneTree

func _initialize():
    var scene = Node3D.new()
    root.add_child.call_deferred(scene)
    run.call_deferred(scene)

func test_sample(player: AnimationPlayer, target: Node3D, time: float, expected: float):
    player.seek(time, true)
    assert(is_equal_approx(target.position.x, expected))
    print("seek ", time, " -> X ", target.position.x)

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
    var i = anim.add_track(Animation.TYPE_VALUE)
    anim.track_set_path(i, "Target:position:x")
    anim.track_insert_key(i, 0.0, 0.75)
    anim.track_insert_key(i, 0.5, -0.75)
    var library = AnimationLibrary.new()
    library.add_animation("X", anim)
    player.add_animation_library("", library)
    player.play("X")
    test_sample(player, target, 0.625, -0.75)
    anim.track_remove_key(i, 1)
    anim.track_insert_key(i, 0.75, -0.75)
    test_sample(player, target, 0.625, -0.5)
    anim.track_remove_key(i, 1)
    test_sample(player, target, 0.625, 0.75)
    anim.track_insert_key(i, 0.75, -0.75)
    player.seek(0.0, true)
    var packed = PackedScene.new()
    assert(packed.pack(scene) == OK)
    assert(ResourceSaver.save(packed, "user://x_track_drag.tscn") == OK)
    var reopened = ResourceLoader.load("user://x_track_drag.tscn", "", ResourceLoader.CACHE_MODE_IGNORE).instantiate()
    root.add_child(reopened)
    var reopened_player = reopened.get_node("Player")
    reopened_player.play("X")
    test_sample(reopened_player, reopened.get_node("Target"), 0.625, -0.5)
    quit()
