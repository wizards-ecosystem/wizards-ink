// WZAUDIT: concrete array solver and separate measurement scaffolding.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func topKFrequent(numbers []int64, k int64) []int64 {
	counts := make(map[int64]int)
	order := make([]int64, 0)
	for _, value := range numbers {
		if _, found := counts[value]; !found {
			order = append(order, value)
		}
		counts[value]++
	}
	buckets := make([][]int64, len(numbers)+1)
	for _, value := range order {
		buckets[counts[value]] = append(buckets[counts[value]], value)
	}
	answer := make([]int64, 0)
	for count := len(numbers); count > 0; count-- {
		for _, value := range buckets[count] {
			if int64(len(answer)) == k {
				return answer
			}
			answer = append(answer, value)
		}
	}
	return answer
}

func main() {
	if len(os.Args) != 2 && !(len(os.Args) == 3 && os.Args[2] == "--observe") {
		panic("usage: driver CASES [--observe]")
	}
	observe := len(os.Args) == 3
	text, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	rows := strings.Split(strings.TrimSuffix(string(text), "\n"), "\n")
	for index, line := range rows {
		fields := strings.Fields(line)
		if len(fields) == 0 {
			panic("empty input row")
		}
		parameter, err := strconv.ParseInt(fields[0], 10, 64)
		if err != nil {
			panic(err)
		}
		numbers := make([]int64, len(fields)-1)
		for i, token := range fields[1:] {
			value, err := strconv.ParseInt(token, 10, 64)
			if err != nil {
				panic(err)
			}
			numbers[i] = value
		}
		if parameter < 0 {
			panic("negative k outside extension")
		}
		var before, after runtime.MemStats
		if observe {
			warm := topKFrequent(numbers, parameter)
			runtime.KeepAlive(warm)
			runtime.ReadMemStats(&before)
		}
		answer := topKFrequent(numbers, parameter)
		if observe {
			runtime.ReadMemStats(&after)
			record := map[string]any{"case": index, "mallocs": after.Mallocs - before.Mallocs,
				"frees": after.Frees - before.Frees, "total_alloc_bytes": after.TotalAlloc - before.TotalAlloc,
				"heap_alloc_before": before.HeapAlloc, "heap_alloc_after": after.HeapAlloc,
				"boundary": "solver after input construction; one unmeasured warmup; runtime counters include GC"}
			encoded, err := json.Marshal(record)
			if err != nil {
				panic(err)
			}
			if _, err := fmt.Fprintln(os.Stderr, string(encoded)); err != nil {
				panic(err)
			}
		}
		flat := answer
		parts := make([]string, len(flat))
		for i, value := range flat {
			parts[i] = strconv.FormatInt(value, 10)
		}
		if len(parts) == 0 {
			if _, err := fmt.Println("R"); err != nil {
				panic(err)
			}
		} else {
			if _, err := fmt.Println("R " + strings.Join(parts, " ")); err != nil {
				panic(err)
			}
		}
	}
}
