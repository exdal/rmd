/proc/alist()
	set __demir_intrin = "CtorAlist"

/proc/arglist(Args)
	set __demir_intrin = "Arglist"

/datum/holder
	var/list/numbers = list(1 = "a")
	var/list/expanded = list(arglist(list(1)))
	var/list/nested = list("a" = list(2 = "b"))

/proc/test(key)
	. = list("a" = 1, null = 2, (key) = 3, "b")
	. = list("a", -1 = 2)
	. = list("a", arglist(.))
	. = alist(arglist(.))
	. = alist(1 = 2, "a" = 3)
	. = test(arglist(.))
