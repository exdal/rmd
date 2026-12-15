/datum/label/var/text = "declaration"
/datum/label/early/text = "early"
/datum/label/late/text = "late"

/datum/thing/constant = "early"
/datum/thing/runtime = new /datum/label/early
/datum/thing/untyped = new
/datum/thing/twice = new /datum/label/early
/datum/thing/child/inherited = "early"
/datum/thing/replaced = "early"
/datum/thing/shared = "early"
/datum/thing/shared_named = NORTH
/datum/thing/shared_object = new /datum/label/early
/datum/thing/shared_call = matrix(2, MATRIX_SCALE)
/datum/thing/shared_constant_call = rgb(1, 2, 3)
/datum/thing/fixed = "early"

/datum/thing/var/constant = "declaration"
/datum/thing/var/datum/label/runtime = new /datum/label
/datum/thing/var/datum/label/early/untyped
/datum/thing/var/datum/label/twice = new /datum/label
/datum/thing/var/inherited = "declaration"
/datum/thing/var/datum/label/replaced = new /datum/label
/datum/thing/var/static/shared = "declaration"
/datum/thing/var/global/shared_named = "declaration"
/datum/thing/var/static/datum/label/shared_object = new /datum/label
/datum/thing/var/static/matrix/shared_call = "declaration"
/datum/thing/var/static/shared_constant_call = "declaration"
/datum/thing/var/const/fixed = "declaration"

/datum/thing/twice = new /datum/label/late

/proc/main()
	var/datum/thing/child/thing = new
	world.log << thing.constant
	world.log << thing.runtime.text
	world.log << thing.untyped.text
	world.log << thing.twice.text
	world.log << thing.inherited
	world.log << thing.replaced.text
	world.log << thing.shared
	world.log << thing.shared_named
	world.log << thing.shared_object.text
	world.log << thing.shared_call.a
	world.log << thing.shared_constant_call
	world.log << thing.fixed
