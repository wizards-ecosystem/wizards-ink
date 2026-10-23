package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type WordDictionary struct {
	children [26]*WordDictionary
	terminal bool
}

func Constructor() WordDictionary {
	return WordDictionary{}
}

func (d *WordDictionary) AddWord(word string) {
	node := d
	for i := 0; i < len(word); i++ {
		c := word[i] - 'a'
		if node.children[c] == nil {
			node.children[c] = &WordDictionary{}
		}
		node = node.children[c]
	}
	node.terminal = true
}

func (d *WordDictionary) Search(word string) bool {
	return d.matches(word, 0)
}

func (d *WordDictionary) matches(word string, at int) bool {
	if at == len(word) {
		return d.terminal
	}
	if word[at] == '.' {
		for _, child := range d.children {
			if child != nil && child.matches(word, at+1) {
				return true
			}
		}
		return false
	}
	child := d.children[word[at]-'a']
	return child != nil && child.matches(word, at+1)
}

type Command struct {
	opcode int64
	word   string
}

type Result struct {
	query bool
	value bool
}

func runDictionary(commands []Command) []Result {
	dictionary, answers := Constructor(), make([]Result, len(commands))
	for index, command := range commands {
		if command.opcode == 0 {
			dictionary.AddWord(command.word)
		} else {
			answers[index] = Result{true, dictionary.Search(command.word)}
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
			if opcode < 0 || opcode > 1 {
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
			runtime.KeepAlive(runDictionary(commands))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := runDictionary(commands)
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
