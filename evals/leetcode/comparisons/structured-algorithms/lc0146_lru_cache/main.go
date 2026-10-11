package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type CacheNode struct {
	key, value     int64
	previous, next *CacheNode
}
type LruCache struct {
	capacity    int64
	nodes       map[int64]*CacheNode
	front, back *CacheNode
}
type Result struct {
	query bool
	value int64
}

func newCache(capacity int64) *LruCache {
	front, back := &CacheNode{}, &CacheNode{}
	front.next, back.previous = back, front
	return &LruCache{capacity, make(map[int64]*CacheNode, capacity), front, back}
}
func (cache *LruCache) unlink(node *CacheNode) {
	node.previous.next = node.next
	node.next.previous = node.previous
}
func (cache *LruCache) linkFront(node *CacheNode) {
	node.previous, node.next = cache.front, cache.front.next
	node.next.previous = node
	cache.front.next = node
}
func (cache *LruCache) get(key int64) int64 {
	node := cache.nodes[key]
	if node == nil {
		return -1
	}
	cache.unlink(node)
	cache.linkFront(node)
	return node.value
}
func (cache *LruCache) put(key, value int64) {
	node := cache.nodes[key]
	if node != nil {
		node.value = value
		cache.unlink(node)
	} else if int64(len(cache.nodes)) == cache.capacity {
		node = cache.back.previous
		cache.unlink(node)
		delete(cache.nodes, node.key)
		node.key, node.value = key, value
		cache.nodes[key] = node
	} else {
		node = &CacheNode{key: key, value: value}
		cache.nodes[key] = node
	}
	cache.linkFront(node)
}
func runCache(commands [][]int64, capacity int64) []Result {
	cache, answers := newCache(capacity), make([]Result, len(commands))
	for index, command := range commands {
		if command[0] == 0 {
			cache.put(command[1], command[2])
		} else {
			answers[index] = Result{true, cache.get(command[1])}
		}
	}
	return answers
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
		if len(numbers) == 0 || numbers[0] < 0 {
			panic("missing command count")
		}
		commands, cursor := [][]int64{}, 1
		for i := int64(0); i < numbers[0]; i++ {
			if cursor >= len(numbers) {
				panic("missing command")
			}
			opcode := numbers[cursor]
			cursor++
			if opcode != 0 && opcode != 1 {
				panic("unknown command opcode")
			}
			width := 0
			if opcode == 0 {
				width = 2
			} else {
				width = 1
			}
			if cursor+width > len(numbers) {
				panic("missing command argument")
			}
			commands = append(commands, append([]int64{opcode}, numbers[cursor:cursor+width]...))
			cursor += width
		}
		if cursor != len(numbers) {
			panic("trailing command payload")
		}
		if observe {
			runtime.KeepAlive(runCache(commands, parameter))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := runCache(commands, parameter)
		if observe {
			runtime.ReadMemStats(&after)
			runtime.KeepAlive(parsed)
			runtime.KeepAlive(commands)
			if _, err := fmt.Fprintf(os.Stderr, "{\"case\":%d,\"mallocs\":%d,\"frees\":%d,\"total_alloc_bytes\":%d,\"heap_alloc_before\":%d,\"heap_alloc_after\":%d,\"boundary\":\"solver after input construction; one unmeasured warmup and GC; decoded input retained through counter read; runtime counters, not live-object sizes\"}\n", index, after.Mallocs-before.Mallocs, after.Frees-before.Frees, after.TotalAlloc-before.TotalAlloc, before.HeapAlloc, after.HeapAlloc); err != nil {
				panic(err)
			}
		}
		flat := []int64{int64(len(answer))}
		for _, value := range answer {
			if !value.query {
				flat = append(flat, 0)
			} else {
				flat = append(flat, 1, value.value)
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
