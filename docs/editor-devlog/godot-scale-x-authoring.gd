extends SceneTree

func _initialize():
    run.call_deferred()

func value_track(clip: Animation, path: String, keys: Array) -> int:
    var track := clip.add_track(Animation.TYPE_VALUE)
    clip.track_set_path(track, NodePath(path))
    for key in keys:
        clip.track_insert_key(track, key[0], key[1])
    return track

func player_for(scene: Node3D, name_for_player: String, clip: Animation) -> AnimationPlayer:
    var p := AnimationPlayer.new()
    p.name = name_for_player
    scene.add_child(p)
    p.owner = scene
    p.callback_mode_process = AnimationMixer.ANIMATION_CALLBACK_MODE_PROCESS_MANUAL
    var library := AnimationLibrary.new()
    assert(library.add_animation("Clip", clip) == OK)
    assert(p.add_animation_library("", library) == OK)
    p.play("Clip")
    return p

func check(target: Node3D, wanted: float):
    assert(target.position.is_equal_approx(Vector3(.375, .125, 0)))
    assert(target.scale.is_equal_approx(Vector3(wanted, .75, .5)))
    print("position=", target.position, " scale=", target.scale)

func run():
    var scene := Node3D.new()
    root.add_child(scene)
    var target := Node3D.new()
    target.name = "Target"
    scene.add_child(target)
    target.owner = scene
    target.position = Vector3(-.25, .125, 0)
    target.scale = Vector3(.875, .75, .5)
    var translation := Animation.new()
    translation.length = 1.0
    value_track(translation, "Target:position:x", [[0, .25], [1, .75]])
    value_track(translation, "Target:position:y", [[.25, .125]])
    value_track(translation, "Target:position:z", [[.25, 0.0]])
    var tp := player_for(scene, "Translation", translation)
    tp.seek(.25, true)
    check(target, .875)
    var scale := Animation.new()
    scale.length = 1.0
    var key := value_track(scale, "Target:scale:x", [[0, .5], [.75, 1.5]])
    var sp := player_for(scene, "Scale", scale)
    sp.seek(.375, true)
    check(target, 1.0)
    var history := UndoRedo.new()
    history.create_action("Scale X second value")
    history.add_do_method(scale.track_set_key_value.bind(key, 1, 2.0))
    history.add_undo_method(scale.track_set_key_value.bind(key, 1, 1.5))
    history.commit_action()
    sp.seek(.375, true)
    check(target, 1.25)
    assert(history.undo())
    sp.seek(.375, true)
    check(target, 1.0)
    assert(history.redo())
    sp.seek(.375, true)
    check(target, 1.25)
    history.free()
    tp.stop()
    sp.stop()
    # Godot AnimationPlayer writes Node properties; restore the authored base before packing.
    target.position = Vector3(-.25, .125, 0)
    target.scale = Vector3(.875, .75, .5)
    var packed := PackedScene.new()
    assert(packed.pack(scene) == OK)
    assert(ResourceSaver.save(packed, "user://scale-x-authoring.tscn") == OK)
    var reopened := (ResourceLoader.load("user://scale-x-authoring.tscn", "", ResourceLoader.CACHE_MODE_IGNORE) as PackedScene).instantiate()
    root.add_child(reopened)
    var reopened_target := reopened.get_node("Target") as Node3D
    assert(reopened_target.scale == Vector3(.875, .75, .5))
    var reopened_translation := reopened.get_node("Translation") as AnimationPlayer
    var reopened_scale := reopened.get_node("Scale") as AnimationPlayer
    reopened_translation.play("Clip")
    reopened_translation.seek(.25, true)
    reopened_scale.play("Clip")
    reopened_scale.seek(.375, true)
    check(reopened_target, 1.25)
    print("Godot scalar Scale X independent of translation; Undo/Redo and PackedScene reopen PASS")
    quit()
