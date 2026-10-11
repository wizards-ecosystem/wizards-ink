// WZAUDIT: numeric solver with separate observer/protocol scaffolding.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func hoursNeeded(numbers []int64, speed int64) int64 {
	var hours int64
	for _, value := range numbers {
		hours += (value + speed - 1) / speed
	}
	return hours
}

func minEatingSpeed(numbers []int64, hours int64) (int64, bool) {
	if hours < int64(len(numbers)) {
		return 0, false
	}
	low, high := int64(1), int64(1)
	for _, value := range numbers {
		high = max(high, value)
	}
	for low < high {
		middle := low + (high-low)/2
		if hoursNeeded(numbers, middle) <= hours {
			high = middle
		} else {
			low = middle + 1
		}
	}
	return low, true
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
		var before, after runtime.MemStats
		if observe {
			warm, warmFound := minEatingSpeed(numbers, parameter)
			runtime.KeepAlive(warm)
			runtime.KeepAlive(warmFound)
			runtime.ReadMemStats(&before)
		}
		answer, found := minEatingSpeed(numbers, parameter)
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
		if !found {
			if _, err := fmt.Println("R none"); err != nil {
				panic(err)
			}
			continue
		}
		flat := []int64{answer}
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
