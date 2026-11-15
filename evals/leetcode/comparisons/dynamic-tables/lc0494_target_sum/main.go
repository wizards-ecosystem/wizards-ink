package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

func findTargetSumWays(nums []int64, target int64) int64 {
	var total int64
	for _, num := range nums {
		total += num
	}
	if target > total || -target > total {
		return 0
	}
	ways := make([]int64, 2*total+1)
	ways[total] = 1
	for _, num := range nums {
		next := make([]int64, 2*total+1)
		for at, count := range ways {
			if count != 0 {
				next[int64(at)+num] += count
				next[int64(at)-num] += count
			}
		}
		ways = next
	}
	return ways[total+target]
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
		target, numbers := parsed[0], parsed[1:]
		nums, cursor := readVector(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		answer := findTargetSumWays(nums, target)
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
