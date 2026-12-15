/proc/show(list/L)
	for(var/key, value in L)
		. += "[key][value]"

/proc/added()
	var/list/L = list("a" = 1, "b")
	L += "a"
	. = show(L)
	L.Add(list("a" = 2))
	. += " [show(L)]"
	L[2] = "a"
	. += " [show(L)]"

/proc/inserted()
	var/list/L = list("a" = 1, "b")
	L.Insert(1, list("a" = 5, "c" = 5))
	. = show(L)
	L.Splice(1, 2, list("b" = 5))
	. += " [show(L)]"

// losing one copy takes the value from the others
/proc/removed()
	var/list/L = list("a" = 1, "b" = 2, "a")
	var/list/cut = L.Copy()
	cut.Cut(1, 2)
	var/list/shortened = L.Copy()
	shortened.len = 2
	var/list/spliced = L.Copy()
	spliced.Splice(1, 2)
	var/list/written = L.Copy()
	written[1] = "c"
	return "[show(L)] [show(cut)] [show(shortened)] [show(spliced)] [show(written)] [show(L & list("a", "b"))] [show(L.Copy(1, 3))]"

/proc/json()
	return json_encode(list("a" = 1, "a"))
