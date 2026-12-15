/proc/istype(Val, Type)
	set __demir_intrin = "Istype"

/list
	__demir_intrin = "List"

/alist
	__demir_intrin = "Alist"

/datum/thing
	var/checked = istype(missing)

/proc/test()
	var/datum/thing/typed = new
	var/untyped = typed
	var/list/datum/thing/hinted_list = list()
	var/alist/datum/thing/hinted_alist = alist()
	istype(null)
	istype(hinted_list)
	istype(hinted_alist)
	return istype(typed) + istype(untyped)
