/proc/received(x = 7, y)
	. = ""
	for(var/i in 1 to length(args))
		. += "[isnull(args[i]) ? "null" : args[i]],"
	. += "x=[x]"

/datum/parent/proc/foo(x, y)
	return y

/datum/parent/child/foo()
	return ..()

/obj/spot

/obj/renamed/New(where, other)
	..()

/proc/values()
	return list(
		received(1, 2, x = 3),
		received(1, 2, 3, y = 4),
		received(x = 1, x = 2),
		received(1, x = null),
		received(arglist(list("y" = 5))),
	).Join(" ")

/proc/places()
	var/obj/spot/T = new
	var/list/made = list(
		new /obj/spot(T),
		new /obj/spot(loc = T),
		new /obj/spot(extra = T),
		new /obj/renamed(T),
		new /obj/renamed(where = T),
		new /obj/renamed(null, other = T),
	)
	. = ""
	for(var/obj/O in made)
		. += "[O.loc == T]"

/proc/colors()
	return list(
		rgb(b = 1, g = 2, r = 3),
		rgb(1.5, 2.6, 300, alpha = 4),
		rgb(200, 30, 77, space = COLORSPACE_HSV),
		rgb(h = 345, s = 12, l = 33),
		rgb(hue = 10, chroma = 60, luminance = 20),
	).Join(" ")

/proc/unknown_name()
	received(1, bogus = 5)

/proc/name_of_the_parent()
	var/datum/parent/child/D = new
	D.foo(y = 5)

/proc/positional_after_named()
	received(y = 5, 1)

/proc/name_for_a_list()
	var/list/L = list(1)
	L.Add(2, bogus = 3)

/proc/name_without_a_constructor()
	new /datum/parent(bogus = 5)
