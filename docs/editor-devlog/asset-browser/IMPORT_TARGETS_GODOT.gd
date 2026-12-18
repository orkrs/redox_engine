extends SceneTree

func _initialize():
    var local = ProjectSettings.globalize_path("res://textures/a.png")
    var other = ProjectSettings.globalize_path("res://textures/b.png")
    var foreign = ProjectSettings.globalize_path("res://").path_join("../outside.png").simplify_path()
    var targets = []
    for path in [local, local, other, foreign]:
        var record = ProjectSettings.localize_path(path)
        if record.begins_with("res://") and not targets.has(record):
            targets.append(record)
    assert(targets == ["res://textures/a.png", "res://textures/b.png"])
    print("GODOT_IMPORT_TARGETS ", targets)
    quit()
