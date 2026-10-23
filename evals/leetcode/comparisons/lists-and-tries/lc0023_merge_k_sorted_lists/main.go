package main

import (
	"bufio"
	"container/heap"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type ListNode struct {
	Val  int64
	Next *ListNode
}

type nodeHeap []*ListNode

func (h nodeHeap) Len() int           { return len(h) }
func (h nodeHeap) Less(i, j int) bool { return h[i].Val < h[j].Val }
func (h nodeHeap) Swap(i, j int)      { h[i], h[j] = h[j], h[i] }
func (h *nodeHeap) Push(x any)        { *h = append(*h, x.(*ListNode)) }
func (h *nodeHeap) Pop() any {
	old := *h
	node := old[len(old)-1]
	*h = old[:len(old)-1]
	return node
}

func mergeKLists(lists []*ListNode) *ListNode {
	pending := nodeHeap{}
	for _, node := range lists {
		if node != nil {
			pending = append(pending, node)
		}
	}
	heap.Init(&pending)
	dummy := &ListNode{}
	tail := dummy
	for pending.Len() > 0 {
		node := heap.Pop(&pending).(*ListNode)
		tail.Next = node
		tail = node
		if node.Next != nil {
			heap.Push(&pending, node.Next)
		}
	}
	return dummy.Next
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

func build(values []int64) *ListNode {
	var head *ListNode
	for index := len(values) - 1; index >= 0; index-- {
		head = &ListNode{Val: values[index], Next: head}
	}
	return head
}

func buildAll(rows [][]int64) []*ListNode {
	lists := make([]*ListNode, len(rows))
	for i, row := range rows {
		lists[i] = build(row)
	}
	return lists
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
		if len(numbers) == 0 || numbers[0] < 0 {
			panic("missing list count")
		}
		rows, cursor := [][]int64{}, 1
		for i := int64(0); i < numbers[0]; i++ {
			var row []int64
			row, cursor = readVector(numbers, cursor)
			rows = append(rows, row)
		}
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		lists := buildAll(rows)
		if observe {
			runtime.KeepAlive(mergeKLists(buildAll(rows)))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := mergeKLists(lists)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(rows)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		fmt.Fprint(output, "R")
		for node := answer; node != nil; node = node.Next {
			fmt.Fprintf(output, " %d", node.Val)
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
