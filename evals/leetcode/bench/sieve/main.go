// WZAUDIT: bench sieve twin (Go). Same sieve to 10_000_000 over a []bool, same checksum line
// as main.wzi.
package main

import "fmt"

func main() {
	limit := 10_000_000
	modulus := 1_000_000_007
	composite := make([]bool, limit+1)
	count := 0
	checksum := 0
	for i := 2; i <= limit; i++ {
		if !composite[i] {
			count++
			checksum = (checksum*31 + i) % modulus
			if i*i <= limit {
				for j := i * i; j <= limit; j += i {
					composite[j] = true
				}
			}
		}
	}
	fmt.Printf("sieve count=%d checksum=%d\n", count, checksum)
}
