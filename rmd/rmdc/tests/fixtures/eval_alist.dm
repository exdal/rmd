/datum/holder
	var/alist/planes = alist(-5 = "floor")

/proc/main()
	var/alist/A = alist("a" = 1, 5 = "five")
	A[-5] = "minus"
	A["a"] += 1
	world.log << "keys: [A["a"]] [A[5]] [A[-5]] [isnull(A[1])] [A.len]"

	var/datum/holder/holder = new
	holder.planes[-105] = -5
	world.log << "member: [holder.planes[-5]] [holder.planes[-105]]"

	A = alist("a" = 1)
	A += "a"
	var/kept = A["a"]
	A += alist("a" = 2)
	var/kept_again = A["a"]
	A += list("a" = 3)
	world.log << "unique: [kept] [kept_again] [A["a"]] [A.len]"

	var/list/L = list("b")
	world.log << "types: [A] [istype(A, /alist)] [istype(A, /list)] [islist(A)] [ispath(/alist, /list)]"
	world.log << "results: [A.Copy()] [A + L] [A | L] [A - L] [L + A]"

	L = list() + alist(5 = 1)
	world.log << "merged: [json_encode(L)] [json_encode(alist(5 = alist()))] [json_encode(alist("a"))]"

	for(var/key, value in alist(5 = "five"))
		world.log << "loop: [key]=[value]"

	world.log << "equivalent: [alist("a" = 1, 2 = 3) ~= alist(2 = 3, "a" = 1)] [alist("a" = 1) ~= alist("a" = 2)]"

	A = alist("a", "b", "c")
	world.log << "removed: [A.Remove("a", "q")] [A.RemoveAll("b", "c")] [A.len]"

	A = new /alist(arglist(list("a" = 1)))
	world.log << "new: [A] [A["a"]] [A.Find("a")]"

	var/alist/unset
	unset += A
	unset["z"] = 1
	world.log << "null: [A["z"]] [(null | A) == A]"

	// a list var can hold an alist, which still uses its own procs
	L = alist("a" = 1)
	L.Add("a", "b")
	world.log << "list var: [L] [L.len] [L["a"]]"
