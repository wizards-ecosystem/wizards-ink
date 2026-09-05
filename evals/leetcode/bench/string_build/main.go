// WZAUDIT: bench string_build twin (Go). Same LCG pieces, strings.Join, strings.Split,
// strconv.Atoi, same checksum line as main.wzi.
package main

import (
	"fmt"
	"strconv"
	"strings"
)

func nextState(state int) int {
	return (state * 48271) % 2147483647
}

func main() {
	n := 1_000_000
	modulus := 1_000_000_007
	parts := make([]string, 0, n)
	state := 12345
	for k := 0; k < n; k++ {
		state = nextState(state)
		v := state % 1_000_000
		parts = append(parts, strconv.Itoa(v))
	}
	joined := strings.Join(parts, ",")
	pieces := strings.Split(joined, ",")
	checksum := 0
	for _, p := range pieces {
		v, err := strconv.Atoi(p)
		if err != nil {
			panic(err)
		}
		checksum = (checksum*31 + v) % modulus
	}
	fmt.Printf("string_build len=%d pieces=%d checksum=%d\n", len(joined), len(pieces), checksum)
}
