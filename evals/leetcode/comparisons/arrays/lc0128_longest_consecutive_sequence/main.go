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

func longestConsecutive(numbers []int64) int64 {
	present := make(map[int64]struct{})
	for _, value := range numbers {
		present[value] = struct{}{}
	}
	best := int64(0)
	for start := range present {
		if _, found := present[start-1]; found {
			continue
		}
		length := int64(1)
		for {
			if _, found := present[start+length]; !found {
				break
			}
			length++
		}
		best = max(best, length)
	}
	return best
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
		if parameter != 0 {
			panic("unused parameter must be zero")
		}
		var before, after runtime.MemStats
		if observe {
			warm := longestConsecutive(numbers)
			runtime.KeepAlive(warm)
			runtime.ReadMemStats(&before)
		}
		answer := longestConsecutive(numbers)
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
