// WZAUDIT: bench two_sum_hash twin (Go). Same LCG, same map pass, same checksum line as main.wzi.
package main

import "fmt"

func nextState(state int) int {
	return (state * 48271) % 2147483647
}

func main() {
	n := 1_000_000
	modulus := 1_000_000_007
	target := 1_999_999
	values := make([]int, n)
	state := 12345
	for i := 0; i < n; i++ {
		state = nextState(state)
		values[i] = state % 2_000_000
	}
	seen := make(map[int]int)
	matches := 0
	checksum := 0
	for i := 0; i < n; i++ {
		value := values[i]
		j := -1
		if found, ok := seen[target-value]; ok {
			j = found
		}
		if j >= 0 {
			matches++
			checksum = (checksum*31 + j) % modulus
			checksum = (checksum*31 + i) % modulus
		}
		seen[value] = i
	}
	checksum = (checksum*31 + matches) % modulus
	fmt.Printf("two_sum_hash n=%d matches=%d checksum=%d\n", n, matches, checksum)
}
