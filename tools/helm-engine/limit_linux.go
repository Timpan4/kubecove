package main

import "golang.org/x/sys/unix"

// limitMemory makes the kernel refuse memory above limit, and the Go runtime then ends the process.
// It covers the writable memory. RLIMIT_AS would also count the address space that Go only reserves.
func limitMemory(limit uint64) error {
	var current unix.Rlimit
	if err := unix.Getrlimit(unix.RLIMIT_DATA, &current); err != nil {
		return err
	}
	limit = min(limit, current.Max)
	return unix.Setrlimit(unix.RLIMIT_DATA, &unix.Rlimit{Cur: limit, Max: limit})
}
