/datum/var/history = ""

/image/New()
	history += "new[length(args)]:[icon_state]:[layer] "
	..()

/image/silent/New()
	history += "silent:[icon_state] "

/image/preset
	icon_state = "preset"
	layer = 7

/mutable_appearance/preset
	icon_state = "preset"
	layer = 7
	var/kept = 1

/obj/source
	icon_state = "source"
	layer = 4
	history = "object"

/proc/describe(image/I)
	return "[I.history]= [I.icon_state]:[I.layer]"

/proc/constructors()
	return "[describe(new /image(null, null, "a", 5))], [describe(image(null, null, "b"))], [describe(new /image/silent(null, null, "c"))]"

/proc/nulls()
	return "[describe(new /image/preset(null, null, null, null))], [describe(new /image/preset(layer = null))]"

/proc/state_second()
	return "[describe(image(null, "a", 5))], [describe(image(null, "b", layer = 6))]"

/proc/wrong_types()
	return "[describe(image("a"))], [describe(image(5, 6, 7, "8"))]"

/proc/copies()
	var/obj/source/S = new
	return "[describe(image(S))], [describe(image(/obj/source))], [describe(new /image/preset(S, null, "b"))]"

/proc/overrides()
	return describe(new /mutable_appearance{layer = 3}(new /obj/source))

/proc/mutable()
	var/obj/source/S = new
	return "[describe(new /mutable_appearance(S))], [describe(new /mutable_appearance(null, S))], [describe(new /mutable_appearance(S, null, "b"))]"

/proc/mutable_defaults()
	var/mutable_appearance/preset/P = new
	return "[describe(P)] [P.kept]"

/proc/location()
	var/obj/source/S = new
	var/image/I = image(null, S)
	return "[I.loc == S] [length(S.contents)]"

/proc/appearance()
	var/obj/source/S = new
	S.screen_loc = "1,1"
	var/mutable_appearance/M = new
	M.history = "own"
	M.appearance = S
	return "[describe(M)] [M.screen_loc]"

/proc/kept_direction()
	var/obj/source/S = new
	S.dir = EAST
	S.density = 1
	S.screen_loc = "1,1"
	var/mutable_appearance/M = new(S)
	. = ""
	for(var/source in list(S, S.appearance, image(S), M, M.appearance))
		for(var/type in list(/obj, /image, /mutable_appearance))
			var/obj/O = new type
			O.dir = NORTH
			O.appearance = source
			. += "[O.dir][O.density][O.screen_loc ? "s" : ""] "

/proc/unknown_argument()
	return image(null, bogus = 1)
