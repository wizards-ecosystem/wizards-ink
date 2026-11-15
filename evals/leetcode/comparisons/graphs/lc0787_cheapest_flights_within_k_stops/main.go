package main

import (
	"bufio"
	"fmt"
	"math"
	"os"
	"strconv"
	"strings"
)

func findCheapestPrice(n int64, flights [][]int64, src, dst, k int64) int64 {
	const unreachable = math.MaxInt64
	cost := make([]int64, n)
	for i := range cost {
		cost[i] = unreachable
	}
	cost[src] = 0
	for range k + 1 {
		before := append([]int64(nil), cost...)
		for _, flight := range flights {
			if before[flight[0]] != unreachable && before[flight[0]]+flight[2] < cost[flight[1]] {
				cost[flight[1]] = before[flight[0]] + flight[2]
			}
		}
	}
	if cost[dst] == unreachable {
		return -1
	}
	return cost[dst]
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
		k, numbers := parsed[0], parsed[1:]
		if len(numbers) < 4 || numbers[3] < 0 || numbers[3] > int64(len(numbers)) || int64(len(numbers)) != 4+3*numbers[3] {
			panic("invalid flight framing")
		}
		n, src, dst := numbers[0], numbers[1], numbers[2]
		flights := make([][]int64, numbers[3])
		for i := range flights {
			flights[i] = numbers[4+3*i : 7+3*i]
		}
		answer := findCheapestPrice(n, flights, src, dst, k)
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
