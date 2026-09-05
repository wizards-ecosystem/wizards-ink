// WZAUDIT: bench sliding_window_chars twin (Go). Same LCG text, map[rune]int of last positions,
// same checksum line as main.wzi.
package main

import (
	"fmt"
	"strings"
)

func nextState(state int) int {
	return (state * 48271) % 2147483647
}

func main() {
	n := 1_000_000
	modulus := 1_000_000_007
	var sb strings.Builder
	state := 12345
	for k := 0; k < n; k++ {
		state = nextState(state)
		sb.WriteRune(rune(97 + state%26))
	}
	text := sb.String()
	chars := []rune(text)
	last := make(map[rune]int)
	start := 0
	best := 0
	checksum := 0
	for i := 0; i < len(chars); i++ {
		c := chars[i]
		j := -1
		if found, ok := last[c]; ok {
			j = found
		}
		if j >= start {
			start = j + 1
		}
		last[c] = i
		width := i - start + 1
		if width > best {
			best = width
		}
		checksum = (checksum*31 + width) % modulus
	}
	fmt.Printf("sliding_window_chars len=%d best=%d checksum=%d\n", len(chars), best, checksum)
}
