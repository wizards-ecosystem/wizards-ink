package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func canFinish(edges [][]int64, count int64) bool {
	followers, incoming := make([][]int64, count), make([]int64, count)
	for _, edge := range edges {
		followers[edge[1]] = append(followers[edge[1]], edge[0])
		incoming[edge[0]]++
	}
	queue := []int64{}
	for index, degree := range incoming {
		if degree == 0 {
			queue = append(queue, int64(index))
		}
	}
	for head := 0; head < len(queue); head++ {
		for _, following := range followers[queue[head]] {
			incoming[following]--
			if incoming[following] == 0 {
				queue = append(queue, following)
			}
		}
	}
	return int64(len(queue)) == count
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: driver CASES")
	}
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
		if len(numbers) < 1 {
			panic("missing edge count")
		}
		edgeCount, cursor := numbers[0], 1
		if edgeCount < 0 || edgeCount > int64((len(numbers)-cursor)/2) || edgeCount*2 != int64(len(numbers)-cursor) {
			panic("invalid edge framing")
		}
		edges := [][]int64{}
		for cursor < len(numbers) {
			edges = append(edges, numbers[cursor:cursor+2])
			cursor += 2
		}
		answer := canFinish(edges, parameter)
		value := int64(0)
		if answer {
			value = 1
		}
		flat := []int64{value}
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
