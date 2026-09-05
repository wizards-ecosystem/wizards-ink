// WZAUDIT: bench lcs_dp twin (Go). Same LCG strings, full 2-D table, same checksum line as main.wzi.
package main

import (
	"fmt"
	"strings"
)

func nextState(state int) int {
	return (state * 48271) % 2147483647
}

func main() {
	m := 3000
	n := 3000
	modulus := 1_000_000_007
	state := 12345
	var sb strings.Builder
	for k := 0; k < m; k++ {
		state = nextState(state)
		sb.WriteByte(byte(97 + state%4))
	}
	a := sb.String()
	sb.Reset()
	for k := 0; k < n; k++ {
		state = nextState(state)
		sb.WriteByte(byte(97 + state%4))
	}
	b := sb.String()
	ac := make([]int, m)
	for i := 0; i < m; i++ {
		ac[i] = int(a[i])
	}
	bc := make([]int, n)
	for i := 0; i < n; i++ {
		bc[i] = int(b[i])
	}
	dp := make([][]int, m+1)
	for i := range dp {
		dp[i] = make([]int, n+1)
	}
	for i := 1; i <= m; i++ {
		for j := 1; j <= n; j++ {
			if ac[i-1] == bc[j-1] {
				dp[i][j] = dp[i-1][j-1] + 1
			} else {
				dp[i][j] = max(dp[i-1][j], dp[i][j-1])
			}
		}
	}
	checksum := 0
	for i := 0; i <= m; i++ {
		checksum = (checksum*31 + dp[i][n]) % modulus
	}
	fmt.Printf("lcs_dp lcs=%d checksum=%d\n", dp[m][n], checksum)
}
