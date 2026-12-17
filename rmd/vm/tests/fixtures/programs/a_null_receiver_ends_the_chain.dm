/datum/node
	var/value
	var/datum/node/next
	var/list/items

/datum/node/proc/itself(argument)
	return next

/datum/node/New()
	next = src
	items = list(1, 2, 3)

/proc/logged(list/log, name, value)
	log += name
	return value

/proc/shown(value)
	return isnull(value) ? "null" : "[value]"

/proc/reads()
	var/datum/node/none
	var/list/log = list()
	. = "[shown(none?.next.value)] [shown(none?.next.next.value)] [shown(none?.items[1])] "
	. += "[shown(none?.itself().value)] [shown(none?.next.itself(logged(log, "argument", 1)))] "
	. += "[shown(none?.items[logged(log, "index", 1)])] [shown(none?.next.value || 7)] [length(log)]"

/proc/writes()
	var/datum/node/none
	var/list/log = list()
	var/set_to = (none?.value = logged(log, "set", 5))
	var/added = (none?.next.value += logged(log, "add", 5))
	var/filled = (none?.next.value ||= logged(log, "or", 5))
	var/item = (none?.items[logged(log, "index", 1)] = logged(log, "item", 5))
	var/into = (none?.value := logged(log, "into", 5))
	return "[shown(set_to)] [shown(added)] [shown(filled)] [shown(item)] [shown(into)] [length(log)]"

/proc/in_the_middle()
	var/datum/node/node = new
	node.next = null
	node.next?.next.value = 5
	node?.next?.items[1] += 5
	return "[shown(node.next?.next.value)] [shown(node?.next?.next.next.value)] [shown(node.value)]"

/proc/loops()
	var/datum/node/none
	. = 0
	for(none?.next.value in list(1, 2))
		.++
	for(var/item in none?.next.items)
		. += 10

/proc/present()
	var/datum/node/node = new
	node?.next.value = 5
	node?.itself().next.value += 5
	node?.items[2] += node?.next.value
	return "[node?.next.value] [node?.next.itself(1).value] [node?.next.items[2]]"

/proc/bad_parentheses()
	var/datum/node/none
	return (none?.next).value

/proc/bad_second_link()
	var/datum/node/node = new
	node.next = null
	return node?.next.value
