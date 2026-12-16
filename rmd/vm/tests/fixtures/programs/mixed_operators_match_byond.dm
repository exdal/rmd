/datum/thing

/obj/turned
	transform = matrix(2, 0, 0, 0, 2, 0)

/proc/shown(value)
	if(isnull(value))
		return "null"

	if(istype(value, /matrix))
		var/matrix/M = value
		return "([M.a],[M.b],[M.c],[M.d],[M.e],[M.f])"

	return islist(value) ? "list [length(value)]" : "[value]"

/proc/number_first(number)
	. = ""
	for(var/other in list(vector(3, 4), matrix(1, 2, 3, 4, 5, 6), list(3), "5", new /datum/thing, /datum/thing))
		. += "[number * other] [number ** other] [number << other] [number >> other];"

/proc/six_first()
	return number_first(6)

/proc/null_first()
	return number_first(null)

/proc/null_bits()
	var/nothing
	. = ""
	for(var/other in list(5.7, "abc", matrix(1, 2, 3, 4, 5, 6), list(3), /datum/thing, null))
		. += "[shown(nothing | other)] [shown(nothing ^ other)] [nothing & other] [nothing / other];"
	var/fraction = 5.7
	. += "[fraction | nothing] [fraction ^ nothing]"

/proc/compared()
	var/datum/thing/thing = new
	var/list/things = list(1)
	var/nothing
	. = "[shown(6 < thing)] [shown(things >= thing)] [shown(nothing <=> things)] [shown("abc" > things)];"
	. += "[nothing < "abc"] [nothing >= ""] [nothing <=> "abc"] ["b" <=> "abc"] ["B" < "a"]"

/proc/matrix_with_null()
	var/matrix/M = matrix(1, 2, 3, 4, 5, 6)
	return "[shown(M * null)] [shown(M / null)] [shown(M + null)] [shown(M - null)] [shown(M * list(2, 4))]"

/proc/double(matrix/M)
	M *= 2

/proc/matrix_in_place()
	var/matrix/M = matrix(1, 2, 3, 4, 5, 6)
	var/matrix/same = M
	same += matrix(1, 1, 1, 1, 1, 1)
	double(M)
	var/matrix/other = M
	other = other / 2
	return "[shown(M)] [M == same] [shown(other)]"

/proc/transform_copies()
	var/obj/turned/O = new
	var/matrix/read = O.transform
	read *= 3
	. = "[shown(O.transform)] "
	O.transform = read
	read.Scale(5)
	. += "[shown(O.transform)] "
	O.transform *= 2
	. += "[shown(O.transform)] "
	O.transform = list(1, 2, 3, 4, 5, 6)
	. += "[shown(O.transform)] "
	O.transform = null
	. += "[shown(O.transform)]"

/proc/bad_matrix_divide()
	var/matrix/M = matrix(1, 2, 3, 4, 5, 6)
	M /= vector(2, 4)

/proc/bad_null_divide()
	var/nothing
	nothing /= vector(1, 2)

/proc/bad_null_or()
	var/nothing
	nothing |= "abc"

/proc/bad_divide()
	var/list/L = list(1)
	return 6 / L

/proc/bad_compare()
	var/list/L = list(1)
	return L < 6

/proc/bad_file_compare()
	return 'a.txt' < "b"
