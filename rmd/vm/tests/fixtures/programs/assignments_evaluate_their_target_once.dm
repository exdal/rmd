/datum/box
	var/value
	var/datum/box/held
	var/list/items = list(1, 2, 3)

/datum/box/proc/itself()
	return src

/datum/box/proc/raise()
	value += 10
	return 1

/datum/box/proc/raised()
	value = 1
	value += raise()
	return value

/datum/box/proc/filled()
	held ||= new
	src.held.value ||= 4
	return "[held.type] [held.value]"

var/list/steps = list()

/proc/noted(name, value)
	steps += name
	return value

/proc/taken()
	. = steps.Join(" ")
	steps.Cut()

/proc/box(datum/box/box)
	return noted("box", box)

/proc/plain()
	var/datum/box/box = new
	box(box).value = noted("value", 1)
	. = "[taken()], "
	box(box).value += noted("value", 1)
	. += "[taken()], "
	box(box).items[noted("index", 1)] += noted("value", 1)
	. += "[taken()], "
	box(box).value++
	. += "[taken()], "
	box(box).value ||= noted("value", 1)
	. += "[taken()], "
	box(box).held ||= noted("value", 1)
	. += taken()

/proc/safe()
	var/datum/box/box = new
	box(box)?.value = noted("value", 1)
	. = "[taken()], "
	box(box)?.items[noted("index", 1)] = noted("value", 1)
	. += "[taken()], "
	box(box).items?[noted("index", 1)] += noted("value", 1)
	. += "[taken()], "
	box(box)?.itself().value += noted("value", 1)
	. += taken()

/proc/index_changes()
	var/list/items = list(1, 2, 3)
	var/i = 1
	items[i++] += 10
	items[i] = ++i
	items[i] += --i
	return "[items.Join(" ")] [i]"

/proc/value_changes_the_target()
	var/datum/box/box = new
	var/number = 1
	number += (number = 5)
	var/raised = 1
	raised += raised++
	return "[box.raised()] [number] [raised]"

/proc/missing_values()
	var/datum/box/box = new
	var/datum/box/other
	other ||= new
	return "[box.filled()] [other.type]"

/proc/parentheses()
	var/datum/box/box = new
	var/number = 1
	(number)++
	(box.value)++
	var/before = (box.value)--
	return "[number] [before] [box.value]"
