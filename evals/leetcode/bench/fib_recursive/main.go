// WZAUDIT: bench fib_recursive twin (Go). Naive fib(32), same line as main.wzi.
package main

import "fmt"

func fib(n int) int {
	if n < 2 {
		return n
	}
	return fib(n-1) + fib(n-2)
}

func main() {
	value := fib(32)
	modulus := 1_000_000_007
	fmt.Printf("fib_recursive fib32=%d checksum=%d\n", value, value%modulus)
}
