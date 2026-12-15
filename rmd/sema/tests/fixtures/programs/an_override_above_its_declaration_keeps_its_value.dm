/datum/thing/path_form = "override"
/datum/thing/var/path_form = "declaration"

/datum/thing
	block_form = "override"
	without_value = "override"
	typed = null
	annotated = null
	overridden_twice = "early"

/datum/thing
	var/block_form = "declaration"
	var/without_value
	var/tmp/datum/thing/typed = "declaration"
	var/annotated = 5 as text|null
	var/overridden_twice = "declaration"

/datum/thing/overridden_twice = "late"
