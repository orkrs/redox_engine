extends SceneTree

func _initialize():
    run.call_deferred()

func run():
    var doc := GLTFDocument.new()
    var state := GLTFState.new()
    assert(doc.append_from_file("res://shared.glb",state) == OK)
    var scene := doc.generate_scene(state)
    var mesh_ref := scene.find_children("*","MeshInstance3D",true,false)[0] as MeshInstance3D
    var branch := Node3D.new()
    root.add_child(branch)
    for color in [Color.RED, Color.BLUE]:
        var child := MeshInstance3D.new()
        child.mesh = mesh_ref.mesh
        var mat := StandardMaterial3D.new()
        mat.albedo_color=color
        child.material_override=mat
        branch.add_child(child)
    var copy := branch.duplicate() as Node3D
    root.add_child(copy)
    assert(copy.get_child_count()==2)
    for i in [0,1]:
        assert(copy.get_child(i) != branch.get_child(i))
        assert(copy.get_child(i).mesh == branch.get_child(i).mesh)
        assert(copy.get_child(i).material_override == branch.get_child(i).material_override)
    assert(copy.get_child(0).material_override != copy.get_child(1).material_override)
    copy.get_child(0).transparency=.25
    assert(is_zero_approx(branch.get_child(0).transparency))
    assert(is_zero_approx(copy.get_child(1).transparency))
    scene.free()
    print("GODOT_DUPLICATE_GLB_PASS: independent nodes and instance property, shared GLB mesh and each matching material resource")
    quit()
