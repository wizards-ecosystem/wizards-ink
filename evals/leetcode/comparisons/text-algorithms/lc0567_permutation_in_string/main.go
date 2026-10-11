// WZAUDIT: text solver and counted-scalar/observer scaffolding.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
	"unicode/utf8"
)

func checkInclusion(pattern, text string) bool {
	width := len(pattern)
	if width > len(text) {
		return false
	}
	var balance [26]int
	for i := range width {
		balance[pattern[i]-'a']--
		balance[text[i]-'a']++
	}
	unbalanced := 0
	for _, value := range balance {
		if value != 0 {
			unbalanced++
		}
	}
	shift := func(index byte, delta int) {
		before := balance[index]
		balance[index] += delta
		if before == 0 && balance[index] != 0 {
			unbalanced++
		}
		if before != 0 && balance[index] == 0 {
			unbalanced--
		}
	}
	for right := width; right < len(text); right++ {
		if unbalanced == 0 {
			return true
		}
		shift(text[right]-'a', 1)
		shift(text[right-width]-'a', -1)
	}
	return unbalanced == 0
}

func readStrings(values []int64) []string {
	if len(values) == 0 || values[0] < 0 || values[0] > int64(len(values)-1) {
		panic("invalid string count")
	}
	texts, at := make([]string, 0), 1
	for range int(values[0]) {
		if at >= len(values) {
			panic("missing scalar count")
		}
		length := values[at]
		at++
		if length < 0 || length > int64(len(values)-at) {
			panic("invalid scalar count")
		}
		characters := make([]rune, int(length))
		for i := range int(length) {
			value := values[at+i]
			if value < 0 || value > 0x10ffff || value >= 0xd800 && value <= 0xdfff {
				panic("invalid scalar")
			}
			characters[i] = rune(value)
		}
		texts = append(texts, string(characters))
		at += int(length)
	}
	if at != len(values) {
		panic("trailing input values")
	}
	return texts
}

func flattenStrings(texts []string) []int64 {
	values := []int64{int64(len(texts))}
	for _, text := range texts {
		values = append(values, int64(utf8.RuneCountInString(text)))
		for _, char := range text {
			values = append(values, int64(char))
		}
	}
	return values
}

func main() {
	if len(os.Args) != 2 && !(len(os.Args) == 3 && os.Args[2] == "--observe") {
		panic("usage: driver CASES [--observe]")
	}
	observe := len(os.Args) == 3
	raw, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	for index, line := range strings.Split(strings.TrimSuffix(string(raw), "\n"), "\n") {
		fields := strings.Split(line, " ")
		values := make([]int64, len(fields))
		for i, token := range fields {
			value, err := strconv.ParseInt(token, 10, 64)
			if err != nil || strconv.FormatInt(value, 10) != token {
				panic("noncanonical integer input")
			}
			values[i] = value
		}
		if len(values) == 0 {
			panic("missing parameter")
		}
		parameter := values[0]
		texts := readStrings(values[1:])
		if parameter != 0 {
			panic("unused parameter")
		}
		if len(texts) != 2 {
			panic("wrong string count")
		}
		var before, after runtime.MemStats
		if observe {
			warm := checkInclusion(texts[0], texts[1])
			runtime.KeepAlive(warm)
			runtime.ReadMemStats(&before)
		}
		answer := checkInclusion(texts[0], texts[1])
		if observe {
			runtime.ReadMemStats(&after)
			encoded, err := json.Marshal(map[string]any{"case": index, "mallocs": after.Mallocs - before.Mallocs,
				"frees": after.Frees - before.Frees, "total_alloc_bytes": after.TotalAlloc - before.TotalAlloc,
				"heap_alloc_before": before.HeapAlloc, "heap_alloc_after": after.HeapAlloc,
				"boundary": "solver after input construction (counted scalars); one unmeasured warmup; runtime counters include GC"})
			if err != nil {
				panic(err)
			}
			if _, err := fmt.Fprintln(os.Stderr, string(encoded)); err != nil {
				panic(err)
			}
		}
		flat := []int64{0}
		if answer {
			flat[0] = 1
		}
		parts := make([]string, len(flat)+1)
		parts[0] = "R"
		for i, value := range flat {
			parts[i+1] = strconv.FormatInt(value, 10)
		}
		if _, err := fmt.Println(strings.Join(parts, " ")); err != nil {
			panic(err)
		}
	}
}
