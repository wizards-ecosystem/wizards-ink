package main

import (
	"bufio"
	"fmt"
	"math"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func reverse(x int32) int32 {
	var reversed int32
	for x != 0 {
		digit := x % 10
		x /= 10
		if reversed > math.MaxInt32/10 || reversed == math.MaxInt32/10 && digit > math.MaxInt32%10 {
			return 0
		}
		if reversed < math.MinInt32/10 || reversed == math.MinInt32/10 && digit < math.MinInt32%10 {
			return 0
		}
		reversed = reversed*10 + digit
	}
	return reversed
}

func main() {
	if len(os.Args) != 2 && !(len(os.Args) == 3 && os.Args[2] == "--observe") {
		panic("usage: driver CASES [--observe]")
	}
	observe := len(os.Args) == 3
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
		if parsed[0] != 0 || len(parsed) != 2 {
			panic("expected a zero parameter and one integer")
		}
		n := int32(parsed[1])
		if int64(n) != parsed[1] {
			panic("input outside int32")
		}
		if observe {
			runtime.KeepAlive(reverse(n))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := reverse(n)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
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
