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

func coinChange(numbers []int64, amount int64) (int64, bool) {
	if amount < 0 {
		return 0, false
	}
	fewest := make([]int64, int(amount)+1)
	for index := 1; index < len(fewest); index++ {
		fewest[index] = -1
	}
	for total := int64(1); total <= amount; total++ {
		best := int64(-1)
		for _, coin := range numbers {
			if coin <= total && fewest[total-coin] >= 0 {
				candidate := fewest[total-coin] + 1
				if best < 0 || candidate < best {
					best = candidate
				}
			}
		}
		fewest[total] = best
	}
	return fewest[amount], fewest[amount] >= 0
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
			warm, warmFound := coinChange(numbers, parameter)
			runtime.KeepAlive(warm)
			runtime.KeepAlive(warmFound)
			runtime.ReadMemStats(&before)
		}
		answer, found := coinChange(numbers, parameter)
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
