/proc/test()
    var/alist/A = new(arglist(list("a", "b")))
    return islist(A) + A.len
