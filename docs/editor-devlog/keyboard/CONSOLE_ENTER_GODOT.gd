extends SceneTree

var submissions: Array[String] = []

func _initialize() -> void:
	call_deferred("_sample")

func _sample() -> void:
	var field := LineEdit.new()
	field.keep_editing_on_text_submit = true
	field.size = Vector2(300, 30)
	root.add_child(field)
	field.text_submitted.connect(func(value: String) -> void:
		submissions.append(value)
		field.clear()
	)
	field.grab_focus()
	field.edit()
	for text in ["help", "help"]:
		field.text = text
		for pressed in [true, false]:
			var event := InputEventKey.new()
			event.keycode = KEY_ENTER
			event.physical_keycode = KEY_ENTER
			event.pressed = pressed
			root.push_input(event)
	var ok := submissions == ["help", "help"] and field.has_focus() and field.is_editing()
	print("GODOT_LINE_EDIT_SUBMIT_KEEP_EDITING ", ok, " count=", submissions.size())
	quit(0 if ok else 1)
