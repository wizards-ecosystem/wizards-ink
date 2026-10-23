package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type TreeNode struct {
	Val   int64
	Left  *TreeNode
	Right *TreeNode
}

func buildTree(preorder []int64, inorder []int64) *TreeNode {
	position := make(map[int64]int, len(inorder))
	for index, value := range inorder {
		position[value] = index
	}
	next := 0
	var build func(low, high int) *TreeNode
	build = func(low, high int) *TreeNode {
		if low == high {
			return nil
		}
		value := preorder[next]
		next++
		middle := position[value]
		left := build(low, middle)
		right := build(middle+1, high)
		return &TreeNode{value, left, right}
	}
	return build(0, len(inorder))
}

func readVector(values []int64, cursor int) ([]int64, int) {
	if cursor >= len(values) {
		panic("missing vector count")
	}
	size := values[cursor]
	cursor++
	if size < 0 || size > int64(len(values)-cursor) {
		panic("invalid vector count")
	}
	return values[cursor : cursor+int(size)], cursor + int(size)
}

func writeTree(root *TreeNode) []int64 {
	queue, slots, kept, fields := []*TreeNode{root}, []int64{}, 0, 0
	for head := 0; head < len(queue); head++ {
		node := queue[head]
		if node == nil {
			slots = append(slots, 0)
			continue
		}
		slots = append(slots, 1, node.Val)
		queue = append(queue, node.Left, node.Right)
		kept, fields = head+1, len(slots)
	}
	return append([]int64{int64(kept)}, slots[:fields]...)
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
		preorder, cursor := readVector(numbers, 0)
		inorder, cursor := readVector(numbers, cursor)
		if cursor != len(numbers) {
			panic("trailing payload")
		}
		if observe {
			runtime.KeepAlive(buildTree(preorder, inorder))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := buildTree(preorder, inorder)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(preorder)
			runtime.KeepAlive(inorder)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		fmt.Fprint(output, "R")
		for _, value := range writeTree(answer) {
			fmt.Fprintf(output, " %d", value)
		}
		fmt.Fprintln(output)
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}
