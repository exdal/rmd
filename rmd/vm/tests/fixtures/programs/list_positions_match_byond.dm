/proc/copy(Start, End)
	var/list/L = list("a", "b", "c")
	return L.Copy(Start, End).Join()

/proc/cut(Start, End)
	var/list/L = list("a", "b", "c")
	L.Cut(Start, End)
	return L.Join()

/proc/splice(Start, End)
	var/list/L = list("a", "b", "c")
	L.Splice(Start, End, "x")
	return L.Join()

/proc/insert(Index)
	var/list/L = list("a", "b", "c")
	L.Insert(Index, "x")
	return L.Join()

/proc/find(Start, End)
	var/list/L = list("a", "b", "c")
	return L.Find("b", Start, End)

/proc/join(Start, End)
	var/list/L = list("a", "b", "c")
	return L.Join("", Start, End)

// 0 and null are the default
/proc/copies()
	return "[copy(0, 0)] [copy(null, null)] [copy(2, 0)] [copy(1, 3)] [copy(1, 4)] [copy(4, 0)] [copy(3, 2)]"

/proc/cuts()
	return "[cut(0, 0)] [cut(null, 2)] [cut(2, 3)] [cut(4, 0)] [cut(3, 2)]"

/proc/inserts()
	return "[insert(0)] [insert(null)] [insert(-2)] [insert(1)] [insert(4)]"

// a start outside of the list is not an error
/proc/finds()
	return "[find(0, 0)] [find(2, 3)] [find(3, 0)] [find(1, 2)] [find(-1, 0)] [find(9, 0)]"

// negative positions count from the end, a backwards range is replaced too
/proc/splices()
	return "[splice(-1, 0)] [splice(2, 2)] [splice(3, 1)] [splice(9, 0)] [splice(null, 2)]"

/proc/joins()
	return "[join(-2, 0)] [join(null, -1)] [join(0, 0)] [join(1, 9)]"

/proc/copy_negative()
	copy(-1, 0)

/proc/copy_past_the_end()
	copy(1, 5)

/proc/cut_negative()
	cut(1, -1)

/proc/splice_without_items()
	var/list/L = list("a")
	L.Splice(-1)

/proc/insert_past_the_end()
	insert(5)

/proc/find_past_the_end()
	find(1, 5)

/proc/swap_zero()
	var/list/L = list("a", "b")
	L.Swap(0, 1)

/proc/swap_negative()
	var/list/L = list("a", "b")
	L.Swap(1, -1)
