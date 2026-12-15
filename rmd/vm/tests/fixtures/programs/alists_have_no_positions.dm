/proc/insert()
	var/alist/A = alist("a", "b")
	A.Insert(1, "c")

/proc/swap()
	var/alist/A = alist("a", "b")
	A.Swap(1, 2)

/proc/splice()
	var/alist/A = alist("a", "b")
	A.Splice(1, 0, "c")

/proc/copy_range()
	var/alist/A = alist("a", "b")
	A.Copy(2)

/proc/cut_range()
	var/alist/A = alist("a", "b")
	A.Cut(1, 2)

/proc/set_len()
	var/alist/A = alist("a", "b")
	A.len = 1

/proc/whole_ranges()
	var/alist/A = alist("a", "b")
	var/alist/B = A.Copy(1, 0)
	var/alist/C = A.Copy()
	var/alist/D = A.Copy()
	A.Cut(1, 0)
	C.Splice()
	D.len = 0
	return "[A.len] [B.len] [C.len] [D.len]"
