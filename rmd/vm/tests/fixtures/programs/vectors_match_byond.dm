/datum/holder
	var/static/list/vector/places = list(vector(-3, -7), vector(3, -7))
	var/static/list/list/vector/keyed = list("a" = list("1" = vector(-4, 0, 24), "2" = vector(4, 0, 4)))
	var/vector/offset = vector(1, 2)

/proc/shown(...)
	. = ""
	for(var/value in args)
		. += "[.  ? " " : ""][isnull(value) ? "null" : value]"

/proc/from_numbers()
	return shown(vector(1, 2), vector(1, 2, 3), vector(null, 1), vector(1, 2, null), new /vector(4, 5))

/proc/from_text()
	return shown(vector("1,2"), vector("1x2X3"), vector(" 1 , -.5 "), vector("1e3,2,"), vector("0x10,2"))

/proc/from_lists_and_vectors()
	var/vector/original = vector(1, 2)
	var/vector/copy = vector(original)
	copy.x = 9
	return shown(vector(list(1, 2)), vector(list(1, null, 3)), original, copy)

/proc/fields()
	var/vector/flat = vector(3, 4)
	var/vector/deep = vector(1, 2, 2)
	return shown(flat.x, flat.y, flat.z, flat.len, flat.size, deep.z, deep.len, deep.size, flat.type)

/proc/writes()
	var/vector/V = vector(1, 2)
	V.x = "text"
	V.y += 3
	V.len = 3
	V.z = 7
	var/before = "[V]"
	V.len = 2
	V.len++
	return shown(before, V)

/proc/sizes()
	var/vector/V = vector(3, 4)
	V.size = 10
	var/longer = "[V]"
	V.size = -5
	var/vector/zero = vector(0, 0)
	zero.size = 5
	var/vector/tiny = vector(1e-30, 1e-30)
	var/vector/huge = vector(1e30, 1e30)
	return shown(longer, V, zero, tiny.size, huge.size)

/proc/as_text()
	var/vector/V = vector(1 / 3, 1e10)
	return shown(V, vector(-0.0, 1e-7), json_encode(list("a" = vector(1, 2))), vector(1e30, 1) * 1e30)

/proc/types()
	var/vector/V = vector(1, 2)
	return shown(istype(V), istype(V, /vector), istype(V, /datum), isnum(V), islist(V), length(V), !vector(0, 0), hascall(V, "Dot"))

/proc/indexes()
	var/vector/V = vector(4, 5, 6)
	return shown(V[1], V[2.9], V[3], V?[1])

/proc/loops()
	var/vector/V = vector(4, 5)
	var/found = 0
	for(var/component in V)
		found++
	for(var/i in 1 to length(V))
		found += V[i]
	return shown(found, 5 in V)

/proc/aliases()
	var/vector/A = vector(1, 2)
	var/vector/B = A
	B += vector(1, 1, 1)
	B *= 2
	var/vector/C = null + A
	C.x = 9
	A = A + vector(1, 1)
	return shown(A, B, C == B)

/proc/scale(vector/V)
	V *= 2

/proc/shrink(vector/V)
	V /= 4

/proc/wrap(vector/V)
	V %= 3
	V %%= 2

/proc/passed()
	var/vector/V = vector(7, 8)
	scale(V)
	var/scaled = "[V]"
	shrink(V)
	var/shrunk = "[V]"
	wrap(V)
	return shown(scaled, shrunk, V)

/proc/static_lists()
	var/datum/holder/first = new
	var/datum/holder/second = new
	first.places[1].x = 50
	var/list/chosen = second.keyed["a"]
	var/vector/place = chosen["2"]
	return shown(second.places[1], second.places[2], place.z)

/proc/type_vars()
	var/datum/holder/first = new
	var/datum/holder/second = new
	first.offset.x = 5
	first.offset += vector(1, 1)
	return shown(first.offset, second.offset)

/proc/equality()
	var/vector/V = vector(1, 2)
	return shown(V == V, V == vector(1, 2), V ~= vector(1, 2), V ~= vector(1, 2, 0), V ~= list(1, 2), V ~! vector(1, 3))

/proc/in_lists()
	var/vector/V = vector(1, 2)
	var/list/L = list(V, vector(3, 4))
	var/found = shown(V in L, vector(1, 2) in L, L.Find(vector(3, 4)), L.Find(vector(3, 4, 0)))
	L -= vector(3, 4)
	L ^= vector(1, 2)
	L += vector(5, 6)
	L[V] = 1
	return shown(found, L.Join(";"), L[vector(1, 2)], L[V])

/proc/sums()
	var/vector/V = vector(1, 2)
	return shown(V + vector(3, 4, 5), V - vector(3, 4, 5), vector(1, 2, 3) - V, V + list(1, 2, 3), -vector(1, -2, 3))

/proc/products()
	var/vector/V = vector(1, 2)
	return shown(V * 2, V * vector(3, 4), V * vector(3, 4, 5), V * null, V * list(3, 4), 2 * V)

/proc/quotients()
	var/vector/V = vector(1, 2)
	return shown(V / 2, V / vector(4, 8), V / vector(4, 8, 2), V / list(2, 4))

/proc/remainders()
	var/vector/V = vector(5.9, -7.9)
	return shown(V % 3, V % vector(3.9, 4, 5), vector(5.5, -7) %% 3, vector(5.5, -7) %% vector(2, 3))

/proc/matrices()
	var/vector/V = vector(1, 2, 3)
	var/matrix/M = matrix(1, 2, 3, 4, 5, 6)
	var/matrix/scaled = M * vector(2, 3)
	var/matrix/shrunk = M / vector(2, 4)
	return shown(V * M, V / M, vector(1, 2) / matrix(1, 2, 3, 2, 4, 6), scaled.b, scaled.f, shrunk.b, shrunk.f)

/proc/dot_and_cross()
	var/vector/V = vector(1, 2, 3)
	return shown(V.Dot(vector(4, 5, 6)), V.Dot(vector(3, 4)), V.Cross(vector(4, 5, 6)), vector(1, 2).Cross(vector(3, 4)))

/proc/interpolation()
	var/vector/V = vector(1, 2)
	return shown(V.Interpolate(vector(3, 6, 9), 0.5), V.Interpolate(vector(3, 6), 2), V.Interpolate(vector(0.3, 0.7), 1), lerp(V, vector(3, 6), 0.5), V)

/proc/normalizing()
	var/vector/V = vector(3, 4)
	var/same = V.Normalize() == V
	return shown(V, same, vector(0, 0).Normalize(), vector(2, 3, 6).Normalize())

/proc/turning()
	var/vector/V = vector(1, 2)
	var/turned = shown(turn(V, 90), turn(V, 30), turn(vector(1, 0, 0), vector(0, 0, 90)), turn(vector(1, 2, 3), vector(30, 40, 50)))
	V.Turn(90)
	return shown(turned, V, vector(1, 0, 0).Turn(vector(0, 0, 90)), vector(1, 2, 3).Turn(vector(30, 40, 50)))

/proc/limits()
	var/vector/V = vector(1, 5)
	return shown(min(V, vector(3, 4)), max(V, vector(3, 4, -5)), max(list(V, vector(0, 9))), min(V, null), clamp(V, vector(4, 2), vector(2, 4)), clamp(V, null, vector(1, 1)))

/proc/rounding()
	var/vector/V = vector(1.5, -1.25)
	return shown(round(V), round(V, 1), round(vector(16, 24), vector(10, 5)), floor(V), ceil(V), trunc(V), fract(V), sign(V))

/proc/angles()
	return shown(arctan(vector(1, 1)), arctan(vector(-1, 0, 5)), vector(sin(90), cos(90)), vector(sin(180), cos(270)), tan(180))

/proc/tangents()
	. = ""
	for(var/angle in list(90, 270, -90, -270, 180, 45, 60))
		. += "[tan(angle)] "

/proc/bad_count()
	return vector(1)

/proc/bad_list()
	return vector(list(1, 2, 3, 4))

/proc/bad_text()
	return vector("1 2")

/proc/bad_component()
	return vector(1, "2")

/proc/bad_new()
	return new /vector

/proc/bad_index()
	var/vector/V = vector(1, 2)
	return V[3]

/proc/bad_index_write()
	var/vector/V = vector(1, 2)
	V[1] = 5

/proc/bad_z()
	var/vector/V = vector(1, 2)
	V.z = 5

/proc/bad_len()
	var/vector/V = vector(1, 2)
	V.len = 4

/proc/bad_sum()
	return vector(1, 2) + 1

/proc/bad_null_sum()
	return vector(1, 2) + null

/proc/bad_quotient()
	return vector(1, 2, 3) / vector(1, 2)

/proc/bad_dividend()
	var/vector/V = vector(1, 2)
	return 2 / V

/proc/bad_shift()
	var/vector/V = vector(1, 2)
	return V << 1

/proc/bad_power()
	return vector(1, 2) ** vector(1, 2)

/proc/bad_comparison()
	return vector(1, 2) < 3

/proc/bad_min()
	return min(vector(1, 2), 3)

/proc/bad_dot()
	return vector(1, 2).Dot(list(1, 2))

/proc/bad_turn()
	return turn(vector(1, 2, 3), 90)

/proc/bad_lerp()
	return lerp(vector(1, 2), 3, 0.5)
