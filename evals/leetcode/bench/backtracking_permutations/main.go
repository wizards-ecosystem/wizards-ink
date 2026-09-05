// WZAUDIT: bench backtracking_permutations twin (Go). Same backtracking over 1..=9, each leaf
// appends a fresh copy of the current slice, same checksum line as main.wzi.
package main

import "fmt"

func permute(current *[]int, used []bool, results *[][]int, n int) {
	if len(*current) == n {
		snapshot := make([]int, n)
		copy(snapshot, *current)
		*results = append(*results, snapshot)
		return
	}
	for i := 0; i < n; i++ {
		if used[i] {
			continue
		}
		used[i] = true
		*current = append(*current, i+1)
		permute(current, used, results, n)
		*current = (*current)[:len(*current)-1]
		used[i] = false
	}
}

func main() {
	n := 9
	modulus := 1_000_000_007
	current := make([]int, 0, n)
	used := make([]bool, n)
	results := make([][]int, 0)
	permute(&current, used, &results, n)
	checksum := 0
	for _, p := range results {
		for _, x := range p {
			checksum = (checksum*31 + x) % modulus
		}
	}
	fmt.Printf("backtracking_permutations count=%d checksum=%d\n", len(results), checksum)
}
