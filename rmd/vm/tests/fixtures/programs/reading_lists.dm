/proc/types()
	var/untyped = list(1)
	var/hashed = alist()
	return "[untyped:type] [hashed:type] [length(typesof(/list, /alist))]"

/proc/calls()
	var/list/L = list()
	return "[hascall(L, "Add")] [hascall(L, "New")] [hascall(L, "Missing")] [hascall(alist(), "Swap")]"

/proc/extremes()
	return "[min(list("b", "a", "c"))] [max("b", "a")] [isnull(min(1, null))] [isnull(max("a", null))] [max(list("a", null))] [isnull(max(list()))] [min(3, 1, 2)]"

/proc/values()
	var/list/L = list("a" = 3, "a", "b" = 2, "c" = "text", "d")
	return "[values_sum(L)] [values_product(L)] [values_dot(L, list("a" = 2, "q" = 9))] [values_sum(null)] [values_product(null)]"

/proc/value_cuts()
	var/list/under = list("a" = 1, "b" = 3, "c" = 5, "d")
	var/list/over = under.Copy()
	var/list/inclusive = under.Copy()
	var/cut = "[values_cut_under(under, 3)] [values_cut_over(over, 3)] [values_cut_over(inclusive, 3, TRUE)]"
	return "[cut] [under.Join()] [over.Join()] [inclusive.Join()]"

/proc/alist_removal()
	var/alist/A = alist("a" = 1, "b" = 2, "c" = 3)
	return "[A.Remove(alist("a" = 1, "b" = 1))] [A.Remove("c", "q")]"

/proc/lengths()
	var/list/L = list("a")
	L.len = -3
	var/negative = L.len
	L.len = 2
	L.len = null
	return "[negative] [L.len]"

/proc/insert_position()
	var/list/L = list("a")
	return "[L.Insert(1, "x", "y")] [L.Insert(2, list())]"

/proc/read(index)
	var/list/L = list("a")
	return L[index]

/proc/zero()
	return read(0)

/proc/past_the_end()
	return read(2)

/proc/negative()
	return read(-1)

/proc/constant_index()
	var/list/L = list()
	return L[1]

/proc/null_list()
	var/list/L
	return L[1]

/proc/null_list_key()
	var/list/L
	return L["a"]

/proc/insert_nothing()
	var/list/L = list("a")
	L.Insert(1)
