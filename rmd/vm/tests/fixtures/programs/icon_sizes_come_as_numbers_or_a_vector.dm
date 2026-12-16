
/proc/describe(icon/I)
    var/vector/V = I.Size()
    return "[I.Width()] [I.Height()] [_dm_icon_size(I, 2.9)] [istype(V, /vector)] [V.x] [V.y] [V.z] [V.len] [V.size]"

/proc/sized()
    return describe(icon('icons/door.dmi'))

/proc/empty()
    return describe(new /icon)
