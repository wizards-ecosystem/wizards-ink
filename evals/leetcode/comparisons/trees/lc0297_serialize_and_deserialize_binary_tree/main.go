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

type Codec struct{}

func (codec *Codec) serialize(root *TreeNode) string {
	tokens := []string{}
	var write func(*TreeNode)
	write = func(node *TreeNode) {
		if node == nil {
			tokens = append(tokens, "#")
			return
		}
		tokens = append(tokens, strconv.FormatInt(node.Val, 10))
		write(node.Left)
		write(node.Right)
	}
	write(root)
	return strings.Join(tokens, ",")
}

func (codec *Codec) deserialize(data string) *TreeNode {
	tokens, next := strings.Split(data, ","), 0
	var read func() *TreeNode
	read = func() *TreeNode {
		token := tokens[next]
		next++
		if token == "#" {
			return nil
		}
		value, err := strconv.ParseInt(token, 10, 64)
		if err != nil {
			panic(err)
		}
		node := &TreeNode{Val: value}
		node.Left = read()
		node.Right = read()
		return node
	}
	return read()
}

func readTree(values []int64, cursor int) (*TreeNode, int) {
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
	nodes := make([]*TreeNode, len(labels))
	for index := len(labels) - 1; index >= 0; index-- {
		children := [2]*TreeNode{}
		for offset := 0; offset < 2; offset++ {
			slot := 2*index + 1 + offset
			if slot < len(slots) && slots[slot] >= 0 {
				children[offset] = nodes[slots[slot]]
			}
		}
		nodes[index] = &TreeNode{labels[index], children[0], children[1]}
	}
	if len(nodes) == 0 {
		return nil, cursor
	}
	return nodes[0], cursor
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
		root, cursor := readTree(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing payload")
		}
		if observe {
			runtime.KeepAlive((&Codec{}).deserialize((&Codec{}).serialize(root)))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := (&Codec{}).deserialize((&Codec{}).serialize(root))
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(root)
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
