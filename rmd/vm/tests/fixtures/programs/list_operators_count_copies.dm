/proc/or()
	var/list/L = list("a", "b")
	return "[(L | list("a", "a", "c", "c")).Join()] [(L | "b").Join()] [(L | "c").Join()]"

/proc/and()
	var/list/L = list("a", "b", "a", "c", "a")
	return "[(L & list("a", "a", "c")).Join()] [(L & "a").Join()] [length(L & "q")]"

/proc/xor()
	var/list/L = list("a", "b", "a")
	return "[(L ^ list("a", "c", "c")).Join()] [(L ^ list("a", "a", "a")).Join()]"

// a lone item takes the first copy, a list takes the last
/proc/xor_item()
	var/list/L = list("a", "b", "a")
	return "[(L ^ "a").Join()] [(L ^ list("a")).Join()] [(L ^ "c").Join()]"

/proc/in_place()
	var/list/L = list("a", "b", "a")
	var/list/alias = L
	L |= list("a", "a", "a", "c")
	var/or = L.Join()
	L &= list("a", "c")
	var/and = L.Join()
	L ^= list("a", "d")
	return "[or] [and] [alias.Join()]"

/proc/null_left()
	var/unset
	var/list/L = list("a")
	var/added = unset + L
	return "[added == L] [(unset | L) == L] [(unset ^ L) == L] [unset & L] [isnull(unset + null)]"

/proc/null_or_in_place()
	var/unset
	unset |= list("a")

/proc/null_xor_in_place()
	var/unset
	unset ^= list("a")
