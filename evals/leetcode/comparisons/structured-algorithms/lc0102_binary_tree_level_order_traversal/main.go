package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func levelOrder(root *Tree) [][]int64 {
	answers := [][]int64{}
	if root == nil {
		return answers
	}
	queue, head := []*Tree{root}, 0
	for head < len(queue) {
		end, row := len(queue), []int64{}
		for head < end {
			node := queue[head]
			queue[head] = nil
			head++
			row = append(row, node.value)
			if node.left != nil {
				queue = append(queue, node.left)
			}
			if node.right != nil {
				queue = append(queue, node.right)
			}
		}
		answers = append(answers, row)
	}
	return answers
}

type Tree struct {
	value       int64
	left, right *Tree
}

func readTree(values []int64, cursor int) (*Tree, int) {
	if cursor >= len(values) {
		panic("missing tree slot count")
	}
	size := values[cursor]
	cursor++
	if size < 0 || size > int64(len(values)-cursor) {
		panic("invalid tree slot count")
	}
	slots, labels, available := []int{}, []int64{}, 1
	for index := int64(0); index < size; index++ {
		if available == 0 || cursor >= len(values) {
			panic("missing or orphan tree slot")
		}
		tag := values[cursor]
		cursor++
		available--
		if tag == 0 {
			slots = append(slots, -1)
		} else {
			if tag != 1 || cursor >= len(values) {
				panic("invalid tree tag or label")
			}
			slots = append(slots, len(labels))
			labels = append(labels, values[cursor])
			cursor++
			available += 2
		}
	}
	if size > 0 && (slots[0] < 0 || slots[len(slots)-1] < 0) {
		panic("noncanonical tree")
	}
	nodes := make([]*Tree, len(labels))
	for index := len(labels) - 1; index >= 0; index-- {
		children := [2]*Tree{}
		for offset := 0; offset < 2; offset++ {
			slot := 2*index + 1 + offset
			if slot < len(slots) && slots[slot] >= 0 {
				children[offset] = nodes[slots[slot]]
			}
		}
		nodes[index] = &Tree{labels[index], children[0], children[1]}
	}
	if len(nodes) == 0 {
		return nil, cursor
	}
	return nodes[0], cursor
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
		parameter, numbers := parsed[0], parsed[1:]
		_ = parameter
		first, cursor := readTree(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing tree payload")
		}
		if observe {
			runtime.KeepAlive(levelOrder(first))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := levelOrder(first)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(first)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(len(answer))}
		for _, row := range answer {
			flat = append(flat, int64(len(row)))
			flat = append(flat, row...)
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
