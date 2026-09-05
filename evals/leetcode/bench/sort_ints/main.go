// WZAUDIT: bench sort_ints twin (Go). Same LCG, sort.Ints, same checksum line as main.wzi.
package main

import (
	"fmt"
	"sort"
)

func nextState(state int) int {
	return (state * 48271) % 2147483647
}

func main() {
	n := 1_000_000
	modulus := 1_000_000_007
	values := make([]int, n)
	state := 12345
	for i := 0; i < n; i++ {
		state = nextState(state)
		values[i] = state
	}
	sort.Ints(values)
	checksum := 0
	for _, v := range values {
		checksum = (checksum*31 + v) % modulus
	}
	last := n - 1
	fmt.Printf("sort_ints n=%d first=%d last=%d checksum=%d\n", n, values[0], values[last], checksum)
}
