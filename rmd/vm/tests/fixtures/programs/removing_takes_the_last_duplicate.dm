/proc/letters()
	return list("a", "b", "a", "c", "a")

/proc/subtract()
	var/list/L = letters()
	return "[(L - "a").Join()] [(L - list("a", "a")).Join()] [(L - list("a", "c", "q")).Join()] [L.Join()]"

/proc/subtract_in_place()
	var/list/L = letters()
	var/list/alias = L
	L -= "a"
	var/once = L.Join()
	L -= list("a", "b")
	return "[once] [alias.Join()]"

/proc/remove()
	var/list/L = letters()
	var/removed = L.Remove("a", list("c", "q"))
	return "[L.Join()] [removed] [L.Remove("q")]"

/proc/remove_all()
	var/list/L = letters()
	var/removed = L.RemoveAll("a")
	return "[L.Join()] [removed]"

// the value of "a" goes with it, even though one is left
/proc/value()
	var/list/L = list("a", "b", "a")
	L["a"] = 1
	L["b"] = 2
	L -= "a"
	return "[L.Join()] [isnull(L["a"])] [L["b"]]"
