/datum/thing
	var/value = 1

/datum/broken/New()
	var/list/empty
	return empty[1]

/proc/divide(amount)
	return 1 / amount

/proc/divide_by_default(amount = divide(0))
	return amount

/proc/error_name(which)
	try
		switch(which)
			if(1)
				divide(0)
			if(2)
				var/datum/thing/missing
				return missing.value
			if(3)
				var/list/empty
				return empty[1]
			if(4)
				var/list/short = list(1)
				return short[5]
			if(5)
				new /datum/broken
			if(6)
				divide_by_default()
			if(7)
				CRASH("crashed")
	catch(var/exception/error)
		return istype(error) ? error.name : "not an exception"

	return "nothing"

/proc/error_names()
	. = list()
	for(var/which in 1 to 8)
		. += error_name(which)

	return jointext(., ", ")

/proc/unused_result()
	var/zero = 0
	try
		var/unused = 1 / zero
		return "not caught"
	catch
		return "caught"

/proc/last_write()
	var/zero = 0
	var/state = "before"
	try
		state = "inside"
		zero = 1 / zero
		state = "after"
	catch
		return state

/proc/rethrown()
	try
		try
			divide(0)
		catch
			divide(0)
	catch(var/exception/error)
		return "outer [error.name]"

/proc/every_iteration()
	. = ""
	for(var/amount in 0 to 3)
		try
			divide(amount % 2)
			. += "[amount]"
		catch
			. += "x"

/proc/test()
	return "[error_names()] | [unused_result()] | [last_write()] | [rethrown()] | [every_iteration()] | [spawn_order()] | [spawn_in_a_loop()]"

/var/order = ""

/proc/spawn_order()
	order = ""
	try
		spawn(-1)
			order += "spawned "
			divide(0)
			order += "wrong "
		order += "resumed"
	catch
		order += "caught "

	return order

/proc/spawn_in_a_loop()
	order = ""
	for(var/letter in list("a", "b", "c"))
		try
			spawn(-1)
				if(letter == "b")
					divide(0)
				order += "s[letter] "
			order += "r[letter] "
		catch
			order += "c[letter] "
	order += "end "

	return order
