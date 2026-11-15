package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"sort"
	"strconv"
	"strings"
)

func mergeIntervals(intervals [][2]int64) [][2]int64 {
	ordered := append([][2]int64(nil), intervals...)
	sort.Slice(ordered, func(i, j int) bool {
		if ordered[i][0] != ordered[j][0] {
			return ordered[i][0] < ordered[j][0]
		}
		return ordered[i][1] < ordered[j][1]
	})
	left, right := ordered[0][0], ordered[0][1]
	answer := make([][2]int64, 0)
	for _, interval := range ordered {
		if interval[0] <= right {
			right = max(right, interval[1])
		} else {
			answer = append(answer, [2]int64{left, right})
			left, right = interval[0], interval[1]
		}
	}
	return append(answer, [2]int64{left, right})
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
	output := bufio.NewWriter(os.Stdout)
	index := 0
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
		parameter, numbers := parsed[0], parsed[1:]
		if len(numbers) < 1 {
			panic("pair count")
		}
		count := numbers[0]
		if count < 0 || count > int64((len(numbers)-1)/2) || 2*count != int64(len(numbers)-1) {
			panic("invalid pair count")
		}
		pairs := make([][2]int64, int(count))
		for j := range pairs {
			pairs[j] = [2]int64{numbers[1+j], numbers[1+int(count)+j]}
		}
		if parameter != 0 {
			panic("unused parameter")
		}
		answer := mergeIntervals(pairs)
		flat := []int64{int64(len(answer))}
		for _, pair := range answer {
			flat = append(flat, pair[0], pair[1])
		}
		fmt.Fprint(output, "R")
		for _, value := range flat {
			fmt.Fprintf(output, " %d", value)
		}
		fmt.Fprintln(output)
		runtime.KeepAlive(answer)
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}
