//go:build !linux && !windows

package main

// limitMemory does nothing. macOS has no limit that it is documented to enforce, so only the soft
// limit of the Go runtime applies there.
func limitMemory(uint64) error { return nil }
