/datum/label/var/text = "declaration"
/datum/label/early/text = "early"
/datum/label/late/text = "late"

/datum/thing/constant = "early"
/datum/thing/runtime = new /datum/label/early
/datum/thing/untyped = new
/datum/thing/twice = new /datum/label/early
/datum/thing/child/inherited = "early"

/datum/thing/var/constant = "declaration"
/datum/thing/var/datum/label/runtime = new /datum/label
/datum/thing/var/datum/label/early/untyped
/datum/thing/var/datum/label/twice = new /datum/label
/datum/thing/var/inherited = "declaration"

/datum/thing/twice = new /datum/label/late

/proc/main()
	var/datum/thing/child/thing = new
	world.log << thing.constant
	world.log << thing.runtime.text
	world.log << thing.untyped.text
	world.log << thing.twice.text
	world.log << thing.inherited
