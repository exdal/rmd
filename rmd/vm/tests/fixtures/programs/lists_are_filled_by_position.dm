/datum/holder
	var/list/repeated = list("a" = 1, "a" = 2)
	var/list/grid[2][3]
	var/list/open[]
	var/list/half_open[2][]

/proc/show(list/L)
	for(var/key, value in L)
		. += "[key][value]"

/proc/pair(first, second)
	return "[first][second]"

/proc/literals()
	var/key = 2
	return "[show(list("a", "a" = 2))] [show(list("a" = 1, "a"))] [show(list("x" = 7, "y", (key) = "z"))] [show(list(null = 1))]"

/proc/initializers()
	var/datum/holder/holder = new
	return "[show(holder.repeated)] [length(holder.grid)] [length(holder.grid[2])] [isnull(holder.open)] [length(holder.half_open)] [isnull(holder.half_open[1])]"

/proc/sizes()
	var/count = 2
	var/list/grid[count][count + 1]
	grid[1][1] = "x"
	var/list/negative = new(-1)
	var/list/text = new("a")
	var/list/empty[]
	return "[length(grid)] [length(grid[2])] [isnull(grid[2][1])] [length(negative)] [length(text)] [isnull(empty)]"

/proc/alists()
	var/alist/from_list = new(arglist(list("a" = 1, "b")))
	var/alist/from_names = new(a = 3, b = 4)
	var/alist/from_null = new(arglist(null))
	return "[from_list["a"]] [from_list.len] [from_names["a"]] [from_names.len] [from_null.len] [pair(arglist(null))]"

// a list made from an alist takes its order
/proc/alist_order()
	var/alist/A = alist(10 = 1, "z" = 1, 2.5 = 1, /obj = 1, "a" = 1)
	A += 0
	A += null
	A[-3] = 1
	var/list/keys = list()
	for(var/key in A)
		keys += isnull(key) ? "null" : "[key]"
	var/list/copied = list() + A
	copied[1] = "null"
	var/alist/numbers = alist(10 = 1, -3 = 1)
	return "[keys.Join(" ")]|[copied.Join("-")]|[jointext(numbers, " ")]"

/proc/repeated_key()
	return list("a" = 1, "a" = 2, "b")

/proc/number_key()
	var/key = 5
	return list("a", (key) = 1)

/proc/new_alist_of_an_item()
	return new /alist("a")

/proc/new_alist_of_an_alist()
	return new /alist(arglist(alist("a" = 1)))
