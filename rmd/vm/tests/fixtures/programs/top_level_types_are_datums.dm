/datum/var/custom = 5

/datum/var/made_by

/datum/proc/hello()
	return "hello [type]"

/datum/New()
	made_by += "datum"

/foo

/foo/New()
	made_by += "foo "
	..()

/foo/bar
	custom = 6

/client
	parent_type = /datum

/client/foo

/proc/parents()
	var/datum/D = new
	var/foo/F = new
	var/foo/bar/B = new
	return "[isnull(D.parent_type)] [F.parent_type] [B.parent_type] [istype(F, /datum)] [ispath(/icon, /datum)]"

/proc/inherited()
	var/foo/F = new
	var/foo/bar/B = new
	var/matrix/M = new
	return "[F.made_by], [F.custom] [B.custom], [F.hello()], [M:hello()] [M:custom]"

/proc/built_in(type)
	var/datum/D = new type
	return "[D.made_by] [D.custom] [D.hello()] [istype(D, /datum)]"

/proc/atoms()
	return "[/atom::parent_type] [built_in(/obj)], [/image::parent_type] [built_in(/image)]"

/proc/outside()
	return "[ispath(/list, /datum)] [ispath(/savefile, /datum)] [ispath(/world, /datum)] [ispath(/client, /datum)]"

/proc/types()
	var/list/outside = typesof(/list, /alist, /savefile, /vector, /pixloc, /callee, /client, /client/foo)
	return "[length(typesof(/foo))] [length(outside)]"
