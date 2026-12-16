/datum/thing
	var/icon_state

/proc/shown(value)
	if(isnull(value))
		return "null"

	return istext(value) ? "text" : "other"

/proc/stored(datum/target)
	var/obj/source = new
	var/list/values = list("abc", "", 5, null, new /datum/thing, list("x"), /obj, source.appearance, image(null, "x"))
	. = ""
	for(var/i in 1 to length(values))
		target.vars["icon_state"] = "before"
		target:icon_state = values[i]
		. += "[shown(target:icon_state)] "

/proc/on_obj()
	return stored(new /obj)

/proc/on_image()
	return stored(image(null, "x"))

/proc/on_mutable_appearance()
	return stored(new /mutable_appearance)

/proc/on_datum()
	return stored(new /datum/thing)

/proc/by_name()
	var/obj/target = new
	target.vars["icon_state"] = 5

	return shown(target.icon_state)
