package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type TrieNode struct {
	children [26]*TrieNode
	word     string
	terminal bool
}

func findWords(board [][]byte, words []string) []string {
	root := &TrieNode{}
	for _, word := range words {
		node := root
		for i := 0; i < len(word); i++ {
			c := word[i] - 'a'
			if node.children[c] == nil {
				node.children[c] = &TrieNode{}
			}
			node = node.children[c]
		}
		node.word, node.terminal = word, true
	}
	found := []string{}
	var explore func(row, col int, parent *TrieNode)
	explore = func(row, col int, parent *TrieNode) {
		letter := board[row][col]
		if letter == '#' || parent.children[letter-'a'] == nil {
			return
		}
		node := parent.children[letter-'a']
		if node.terminal {
			found = append(found, node.word)
			node.terminal = false
		}
		board[row][col] = '#'
		if row > 0 {
			explore(row-1, col, node)
		}
		if row+1 < len(board) {
			explore(row+1, col, node)
		}
		if col > 0 {
			explore(row, col-1, node)
		}
		if col+1 < len(board[row]) {
			explore(row, col+1, node)
		}
		board[row][col] = letter
		if !node.terminal && node.children == [26]*TrieNode{} {
			parent.children[letter-'a'] = nil
		}
	}
	for row := range board {
		for col := range board[row] {
			explore(row, col, root)
		}
	}
	return found
}

func copyBoard(board [][]byte) [][]byte {
	out := make([][]byte, len(board))
	for i, row := range board {
		out[i] = append([]byte(nil), row...)
	}
	return out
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
		if parameter != 0 {
			panic("unused parameter")
		}
		if len(numbers) < 2 || numbers[0] < 0 || numbers[1] < 0 {
			panic("board shape")
		}
		rows, cols := int(numbers[0]), int(numbers[1])
		if 2+rows*cols >= len(numbers) {
			panic("board cells")
		}
		board := make([][]byte, rows)
		for r := range board {
			board[r] = make([]byte, cols)
			for c := range board[r] {
				board[r][c] = byte(numbers[2+r*cols+c])
			}
		}
		cursor := 2 + rows*cols
		count := numbers[cursor]
		cursor++
		if count < 0 {
			panic("word count")
		}
		words := make([]string, 0, count)
		for i := int64(0); i < count; i++ {
			if cursor >= len(numbers) {
				panic("missing word")
			}
			size := numbers[cursor]
			cursor++
			if size < 0 || size > int64(len(numbers)-cursor) {
				panic("word length")
			}
			letters := make([]byte, size)
			for j := range letters {
				letters[j] = byte(numbers[cursor+j])
			}
			words = append(words, string(letters))
			cursor += int(size)
		}
		if cursor != len(numbers) {
			panic("trailing values")
		}
		if observe {
			runtime.KeepAlive(findWords(copyBoard(board), words))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := findWords(board, words)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(words)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(len(answer))}
		for _, word := range answer {
			flat = append(flat, int64(len(word)))
			for i := 0; i < len(word); i++ {
				flat = append(flat, int64(word[i]))
			}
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
