package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

// Partial counts may wrap; Go defines signed overflow as wrapping, exact for answers below 2^31.
func change(amount int64, coins []int64) int64 {
	ways := make([]int64, amount+1)
	ways[0] = 1
	for _, coin := range coins {
		for total := coin; total <= amount; total++ {
			ways[total] += ways[total-coin]
		}
	}
	return ways[amount]
}

func readVector(values []int64, cursor int) ([]int64, int) {
	if cursor >= len(values) {
		panic("missing vector count")
	}
	size := values[cursor]
	cursor++
	if size < 0 || size > int64(len(values)-cursor) {
		panic("invalid vector count")
	}
	return values[cursor : cursor+int(size)], cursor + int(size)
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: driver CASES")
	}
	file, err := os.Open(os.Args[1])
	if err != nil {
		panic(err)
	}
	defer file.Close()
	scanner := bufio.NewScanner(file)
	scanner.Buffer(make([]byte, 4096), 64*1024*1024)
	output, index := bufio.NewWriter(os.Stdout), 0
	for scanner.Scan() {
		tokens := strings.Split(scanner.Text(), " ")
		parsed := make([]int64, len(tokens))
		for j, token := range tokens {
			value, err := strconv.ParseInt(token, 10, 64)
			if err != nil || strconv.FormatInt(value, 10) != token {
				panic("noncanonical integer")
			}
			parsed[j] = value
		}
		amount, numbers := parsed[0], parsed[1:]
		coins, cursor := readVector(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		answer := change(amount, coins)
		fmt.Fprintf(output, "R %d\n", answer)
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}
