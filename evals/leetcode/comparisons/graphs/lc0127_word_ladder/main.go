package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"slices"
	"strconv"
	"strings"
)

func ladderLength(beginWord, endWord string, wordList []string) int64 {
	if !slices.Contains(wordList, endWord) {
		return 0
	}
	buckets := map[string][]string{}
	for _, word := range wordList {
		for i := range len(word) {
			key := word[:i] + "*" + word[i+1:]
			buckets[key] = append(buckets[key], word)
		}
	}
	seen, frontier, length := map[string]bool{beginWord: true}, []string{beginWord}, int64(1)
	for len(frontier) > 0 {
		length++
		next := []string{}
		for _, word := range frontier {
			for i := range len(word) {
				key := word[:i] + "*" + word[i+1:]
				for _, neighbour := range buckets[key] {
					if neighbour == endWord {
						return length
					}
					if !seen[neighbour] {
						seen[neighbour] = true
						next = append(next, neighbour)
					}
				}
				delete(buckets, key)
			}
		}
		frontier = next
	}
	return 0
}

func readStrings(numbers []int64, cursor, count int) ([]string, int) {
	texts := make([]string, count)
	for k := range texts {
		if cursor >= len(numbers) {
			panic("missing string length")
		}
		length := int(numbers[cursor])
		cursor++
		if length < 0 || length > len(numbers)-cursor {
			panic("invalid string length")
		}
		runes := make([]rune, length)
		for j := range runes {
			runes[j] = rune(numbers[cursor+j])
		}
		texts[k] = string(runes)
		cursor += length
	}
	return texts, cursor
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
		if parsed[0] != 0 {
			panic("unused parameter must be zero")
		}
		numbers := parsed[1:]
		ends, cursor := readStrings(numbers, 0, 2)
		if cursor >= len(numbers) || numbers[cursor] < 0 || numbers[cursor] > int64(len(numbers)) {
			panic("invalid word count")
		}
		wordList, cursor := readStrings(numbers, cursor+1, int(numbers[cursor]))
		if cursor != len(numbers) {
			panic("trailing payload")
		}
		if observe {
			runtime.KeepAlive(ladderLength(ends[0], ends[1], wordList))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := ladderLength(ends[0], ends[1], wordList)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(wordList)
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
