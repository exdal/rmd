/datum/box
	var/value

/proc/shown(value)
	if(isnull(value))
		return "null"

	if(islist(value))
		return "list [length(value)]"

	return istype(value, /datum/box) ? "box" : "[value]"

/proc/unary(value)
	var/raised = value
	var/lowered = value
	var/before = raised++
	var/after = --lowered
	var/negative = istype(value, /vector) ? "" : -value
	return "[negative] [~value] [shown(before)] [raised] [after] [lowered]"

/proc/of_vector()
	return unary(vector(1, 2))

/proc/of_datum()
	return unary(new /datum/box)

/proc/of_list()
	return unary(list(1, 2))

/proc/of_text()
	return unary("5")

/proc/of_path()
	return unary(/datum/box)

/proc/of_null()
	return unary(null)

/proc/of_number()
	return unary(5.7)

/proc/of_negative()
	return unary(-5.7)

/proc/fields_and_items()
	var/datum/box/box = new
	var/vector/kept = vector(1, 2)
	box.value = kept
	var/before = box.value++
	var/list/items = list(kept, "key" = list(1))
	items[1]++
	items["key"]--
	return "[before] [box.value] [items[1]] [items["key"]] [kept]"

/proc/bits()
	. = ""
	for(var/value in list(-1, -5.7, 16777220, 3e9, -3e9))
		. += "[value & 255] [value | 8] [value ^ 3] [value << 1] [value >> 1] [~value];"

/proc/shift_counts()
	. = ""
	for(var/count in list(24, 32, 33, -1))
		. += "[5 << count] [16777215 >> count];"

/proc/shifts_in_place()
	var/low = -1
	low >>= 3
	var/high = 33554432
	high >>= 4
	var/wrapped = 5
	wrapped <<= 33
	return "[low] [high] [wrapped]"
