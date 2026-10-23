package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type Trie struct {
	children [26]*Trie
	terminal bool
}

func Constructor() Trie {
	return Trie{}
}

func (t *Trie) Insert(word string) {
	node := t
	for i := 0; i < len(word); i++ {
		c := word[i] - 'a'
		if node.children[c] == nil {
			node.children[c] = &Trie{}
		}
		node = node.children[c]
	}
	node.terminal = true
}

func (t *Trie) find(prefix string) *Trie {
	node := t
	for i := 0; i < len(prefix) && node != nil; i++ {
		node = node.children[prefix[i]-'a']
	}
	return node
}

func (t *Trie) Search(word string) bool {
	node := t.find(word)
	return node != nil && node.terminal
}

func (t *Trie) StartsWith(prefix string) bool {
	return t.find(prefix) != nil
}

type Command struct {
	opcode int64
	word   string
}

type Result struct {
	query bool
	value bool
}

func runTrie(commands []Command) []Result {
	trie, answers := Constructor(), make([]Result, len(commands))
	for index, command := range commands {
		switch command.opcode {
		case 0:
			trie.Insert(command.word)
		case 1:
			answers[index] = Result{true, trie.Search(command.word)}
		default:
			answers[index] = Result{true, trie.StartsWith(command.word)}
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
		if parsed[0] != 0 {
			panic("unused parameter must be zero")
		}
		numbers := parsed[1:]
		if len(numbers) == 0 || numbers[0] < 0 {
			panic("missing command count")
		}
		commands, cursor := []Command{}, 1
		for i := int64(0); i < numbers[0]; i++ {
			if cursor+1 >= len(numbers) {
				panic("missing command")
			}
			opcode, size := numbers[cursor], numbers[cursor+1]
			cursor += 2
			if opcode < 0 || opcode > 2 {
				panic("unknown command opcode")
			}
			if size < 0 || size > int64(len(numbers)-cursor) {
				panic("invalid word count")
			}
			letters := make([]rune, size)
			for j := range letters {
				letters[j] = rune(numbers[cursor+j])
			}
			commands = append(commands, Command{opcode, string(letters)})
			cursor += int(size)
		}
		if cursor != len(numbers) {
			panic("trailing command payload")
		}
		if observe {
			runtime.KeepAlive(runTrie(commands))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := runTrie(commands)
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
				bit := int64(0)
				if value.value {
					bit = 1
				}
				flat = append(flat, 1, bit)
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
