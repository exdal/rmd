/proc/shown(value)
	return isnull(value) ? "null" : num2text(value, 9)

/proc/formatted(list/numbers, digits)
	. = ""
	for(var/number in numbers)
		. += "[num2text(number, digits)] "

/proc/in_radix(number, digits)
	. = ""
	for(var/radix in list(2, 8, 10, 16.9, 36))
		. += "'[num2text(number, digits, radix)]' "

/proc/read(list/texts, radix)
	. = ""
	for(var/text in texts)
		. += "[isnull(radix) ? shown(text2num(text)) : shown(text2num(text, radix))] "

/proc/remainder(number, divisor)
	return "[number % divisor] [number %= divisor] "

/proc/failure(value, radix, reads)
	try
		return reads ? text2num(value, radix) : num2text(value, 0, radix)
	catch(var/exception/error)
		return error.name

/proc/default_digits()
	. = ""
	for(var/number in list(0, 5.7, 999999, 1000000, 1234567, 16777215, 1e-5, -255))
		. += "[num2text(number)] "

/proc/few_digits()
	return formatted(list(5.7, 255, 2.5, 3.5, 0.00012345), 0) + formatted(list(245, 0.125, 0.375, 123456789), 2.9)

/proc/many_digits()
	return formatted(list(5.7, 1e-5, 123456789), 12) + formatted(list(1e30, 0.1), 1000)

/proc/not_a_number()
	return formatted(list(null, "5", list(1)), 3) + num2text(255, "8") + num2text(255, null)

/proc/radixes()
	return in_radix(255, 4) + in_radix(-5.7, 0) + in_radix(0, 0) + in_radix(0, 2)

/proc/radix_limits()
	return in_radix(1e10, 0) + num2text(5, 40, 2)

/proc/bad_radixes()
	. = ""
	for(var/radix in list(0, 1, -2, 37, null, "16"))
		. += "[failure(255, radix, FALSE)], [failure("ff", radix, TRUE)], [failure(5, radix, TRUE)];"

/proc/reads_decimal()
	return read(list("", " +5 x", "x5", ".5", "5.", ".", "-.5e1", "1e", "1e+", "1.e2", "1.5.5", "1 2", "- 5"))

/proc/reads_limits()
	return read(list("inf", "nan", "1e39", "-1e400", "1e-400", "3.4028235e38", "16777217", "1.00000005960464477539062500001"))

/proc/reads_hexadecimal()
	return read(list("0x1F", "-0X1f", "0x", "0xg", "0x1.8", "0x.8", "0x1p3", "0x1.8p-1", "0x1ffffffff"))

/proc/reads_values()
	return read(list(null, -5.7, list(1), new /datum)) + shown(text2num(5.7, 16)) + shown(text2num(5.7, 99))

/proc/reads_radix()
	return read(list("ff", "0xFF", "-0x10", "a.8", "fffffffff", "0x", "g", "1e3", "--5", " -5"), 16) + read(list("zz", "z.i"), 36)

/proc/reads_radix_exponents()
	return read(list("1.1e2", "1e-3", "1e 3", "1012", ".1", "1e", "2"), 2) + read(list("1e3"), 14) + read(list("1e3"), 15)

/proc/reads_radix_fractions()
	return read(list("7.7777777777777", "1.-5", "1. 5", "5.x", "-0.4"), 8)

/proc/negative_zeros()
	var/zero = 0
	var/one = 1
	var/negative = -zero
	. = "[negative] [num2text(negative)] [num2text(-one % one)] [num2text(-one %% one)] [num2text(fract(-one))] "
	. += read(list("-0", "-0x0")) + read(list("-0"), 8)

/proc/fractions()
	var/huge = 1e30
	var/infinity = huge * huge
	return formatted(list(fract(-7.75), fract(infinity), fract(-infinity), fract(5.5)), 6)

/proc/remainders()
	var/large = 1e12
	return formatted(list(large % 1000, -large % 1000, 2147483648 % large, 1000 % large, large %% 1000), 6)

/proc/passed_remainders()
	return remainder(1e12, 1000) + remainder(-1e12, 7) + remainder(2147483648, 3) + remainder(-7.9, 3.9)
