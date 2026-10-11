// WZAUDIT: original numeric/matrix solver and explicit allocation interval.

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

func median(first, second []int64) float64 {
	if len(first) > len(second) {
		first, second = second, first
	}
	low, high := 0, len(first)
	half := (len(first) + len(second) + 1) / 2
	for low <= high {
		a := (low + high) / 2
		b := half - a
		leftA, leftB := math.Inf(-1), math.Inf(-1)
		rightA, rightB := math.Inf(1), math.Inf(1)
		if a > 0 {
			leftA = float64(first[a-1])
		}
		if b > 0 {
			leftB = float64(second[b-1])
		}
		if a < len(first) {
			rightA = float64(first[a])
		}
		if b < len(second) {
			rightB = float64(second[b])
		}
		if leftA <= rightB && leftB <= rightA {
			left := max(leftA, leftB)
			if (len(first)+len(second))%2 == 1 {
				return left
			}
			return (left + min(rightA, rightB)) / 2
		}
		if leftA > rightB {
			high = a - 1
		} else {
			low = a + 1
		}
	}
	panic("unordered median input")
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
		if len(numbers) < 1 || numbers[0] < 0 || numbers[0] > int64(len(numbers)-1) {
			panic("vector count")
		}
		count := int(numbers[0])
		values := numbers[1 : 1+count]
		cursor := 1 + count
		if cursor >= len(numbers) || numbers[cursor] < 0 || numbers[cursor] != int64(len(numbers)-cursor-1) {
			panic("second vector count")
		}
		second := numbers[cursor+1:]
		if parameter != 0 {
			panic("unused parameter")
		}
		if observe {
			runtime.KeepAlive(median(values, second))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := median(values, second)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(values)
			runtime.KeepAlive(second)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(answer * 2)}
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
