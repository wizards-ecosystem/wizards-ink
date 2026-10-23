package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

type MinStack struct {
	values, floors []int64
}

func Constructor() MinStack {
	return MinStack{}
}

func (s *MinStack) Push(val int64) {
	floor := val
	if len(s.floors) > 0 && s.floors[len(s.floors)-1] < val {
		floor = s.floors[len(s.floors)-1]
	}
	s.values = append(s.values, val)
	s.floors = append(s.floors, floor)
}

func (s *MinStack) Pop() {
	s.values = s.values[:len(s.values)-1]
	s.floors = s.floors[:len(s.floors)-1]
}

func (s *MinStack) Top() int64 {
	return s.values[len(s.values)-1]
}

func (s *MinStack) GetMin() int64 {
	return s.floors[len(s.floors)-1]
}

type Result struct {
	query bool
	value int64
}

func runStack(commands [][]int64) []Result {
	stack, answers := Constructor(), make([]Result, len(commands))
	for index, command := range commands {
		switch command[0] {
		case 0:
			stack.Push(command[1])
		case 1:
			stack.Pop()
		case 2:
			answers[index] = Result{true, stack.Top()}
		default:
			answers[index] = Result{true, stack.GetMin()}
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
		commands, cursor := [][]int64{}, 1
		for i := int64(0); i < numbers[0]; i++ {
			if cursor >= len(numbers) {
				panic("missing command")
			}
			opcode := numbers[cursor]
			cursor++
			if opcode < 0 || opcode > 3 {
				panic("unknown command opcode")
			}
			width := 0
			if opcode == 0 {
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
			runtime.KeepAlive(runStack(commands))
			runtime.GC()
		}
		var before, after runtime.MemStats
		if observe {
			runtime.ReadMemStats(&before)
		}
		answer := runStack(commands)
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
