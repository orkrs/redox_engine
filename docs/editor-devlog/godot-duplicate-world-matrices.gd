extends SceneTree

func _initialize():
    run.call_deferred()

func run():
    var doc := GLTFDocument.new()
    var state := GLTFState.new()
    assert(doc.append_from_file("res://shared.glb",state)==OK)
    var imported := doc.generate_scene(state)
    var source := imported.find_children("*","MeshInstance3D",true,false)[0] as MeshInstance3D
    var a := Node3D.new()
    root.add_child(a)
    a.transform = Transform3D(Basis(Vector3.BACK,.25),Vector3(-.65,.2,0))
    for y in [-.65,.45]:
        var child := MeshInstance3D.new()
        child.mesh=source.mesh
        child.transform = Transform3D(Basis.IDENTITY.scaled(Vector3.ONE*.35),Vector3(0,y,.5))
        a.add_child(child)
    var b := a.duplicate() as Node3D
    root.add_child(b)
    b.position.x += 1.0
    var origins: Array[Vector3] = []
    for parent in [a,b]:
        for i in [0,1]:
            var y := -.65 if i==0 else .45
            var child := parent.get_child(i) as MeshInstance3D
            var expected := Transform3D(Basis(Vector3.BACK,.25),parent.position) * Transform3D(
                Basis.IDENTITY.scaled(Vector3.ONE*.35),Vector3(0,y,.5))
            assert(child.global_transform.is_equal_approx(expected))
            origins.append(child.global_position)
    print("GODOT_DUPLICATE_WORLD_PASS origins=",origins)
    imported.free()
    quit()
