extends SceneTree

func _initialize():
    run.call_deferred()

func make_node(parent: Node, pos: Vector3, rot: Quaternion, size: Vector3) -> Node3D:
    var node := Node3D.new()
    parent.add_child(node)
    node.transform = Transform3D(Basis(rot).scaled_local(size),pos)
    return node

func run():
    var parent := make_node(root,Vector3(4,2,-1),Quaternion(Vector3.BACK,.61),Vector3(2,1,.5))
    var uniform := make_node(root,Vector3(3,1,2),Quaternion(Vector3.RIGHT,.42),Vector3.ONE*1.7)
    var branch := make_node(root,Vector3(-1,.5,2),Quaternion(Vector3.UP,.37),Vector3.ONE)
    var leaf := make_node(branch,Vector3(2,.4,1),Quaternion(Vector3.BACK,.4),Vector3.ONE)
    var world_branch := branch.global_transform
    var world_leaf := leaf.global_transform
    branch.reparent(parent,true)
    var shear := branch.basis.x.normalized().dot(branch.basis.y.normalized())
    assert(absf(shear)>.05)
    assert(branch.global_transform.is_equal_approx(world_branch))
    assert(leaf.global_transform.is_equal_approx(world_leaf))
    print("Nonuniform parent: Godot retains affine basis; normalized local x dot y=",shear,
          "; branch and leaf world transforms unchanged")
    branch.reparent(uniform,true)
    assert(branch.global_transform.is_equal_approx(world_branch))
    assert(leaf.global_transform.is_equal_approx(world_leaf))
    print("GODOT_REPARENT_KEEP_WORLD_PASS")
    quit()
