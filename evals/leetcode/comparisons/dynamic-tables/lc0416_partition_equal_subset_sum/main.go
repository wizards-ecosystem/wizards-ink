package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

func canPartition(nums []int64) bool {
	var total int64
	for _, num := range nums {
		total += num
	}
	if total%2 != 0 {
		return false
	}
	half := total / 2
	reachable := make([]bool, half+1)
	reachable[0] = true
	for _, num := range nums {
		for value := half; value >= num; value-- {
			reachable[value] = reachable[value] || reachable[value-num]
		}
		if reachable[half] {
			return true
		}
	}
	return false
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
		if parsed[0] != 0 {
			panic("unused parameter must be zero")
		}
		numbers := parsed[1:]
		nums, cursor := readVector(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		answer := canPartition(nums)
		if answer {
			fmt.Fprintln(output, "R 1")
		} else {
			fmt.Fprintln(output, "R 0")
		}
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}
