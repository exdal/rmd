/savefile/foo

/vector/x = 1

/pixloc/New()

/callee/var/a

/world/foo

/child
	parent_type = /savefile

/child/of_world
	parent_type = /world

/child/of_client
	parent_type = /client/foo

/child/of_null
	parent_type = null

/savefile/proc/byond_version()

/savefile/eof = 1

// these are all fine
/savefile/byond_version = 515

/savefile
	byond_version = 515

/client
	parent_type = /datum

/client/foo

/client/var/a

/world
	proc
		bar()

/world/proc/baz()

/grouped
	parent_type = (/child)

/vectors/foo
