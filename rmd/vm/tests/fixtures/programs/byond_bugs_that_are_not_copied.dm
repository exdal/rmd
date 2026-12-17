// no BYOND version up to 516.1691 gets all of these right
var/fifty = 50
var/fifth = fifty/10

/datum/pair
	var/static/tenth = fifty/5
	var/left
	var/right
	var/datum/pair/same

/datum/pair/New()
	same = src

/datum/pair/proc/itself(argument)
	return same

/datum/pair/proc/fill()
	right = 7
	left ||= right
	right = 8
	src.left &&= src.right
	return left

/proc/divided()
	return "[fifth] [/datum/pair::tenth]"

/proc/receivers()
	var/datum/pair/first = new
	var/datum/pair/second = new
	second.left = 5
	first?.itself().left = second.left
	first?.itself(second.left).left += second.left
	first?.right ||= first.left
	return "[first.left] [first.right] [second.left] [first.fill()]"

/proc/increments()
	var/datum/pair/pair = new
	var/datum/pair/none
	var/list/items = list(1, 2)
	pair?.left++
	items?[1]++
	--items?[2]
	var/raised = none?.left++
	return "[pair.left] [items.Join(" ")] [isnull(raised)]"

/proc/labels()
	. = ""
	var/i = 0
	outer:
		while(i++ < 2)
			for(var/j in 1 to 3)
				if(j == 2)
					continue outer
				. += "[i][j] "
	again:
		for(var/k in 1 to 2)
			for(var/j in 1 to 3)
				if(j == 2)
					continue again
				. += "[k][j] "
