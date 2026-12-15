/list/foo
	var/a = 1

/list/mob/var/b

/list
	len = 5

/list/proc/bar()

/list/Add(Item1)

/alist/foo

/alist/New()

/datum/child
	parent_type = /list

/datum/other
	parent_type = /alist

// these are all fine
/list

/listing/foo

/datum/list/foo

/datum/holder
	var/list/mob/contents
