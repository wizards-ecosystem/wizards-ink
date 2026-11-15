package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

func findOrder(numCourses int64, prerequisites [][]int64) []int64 {
	followers, incoming := make([][]int64, numCourses), make([]int64, numCourses)
	for _, pair := range prerequisites {
		followers[pair[1]] = append(followers[pair[1]], pair[0])
		incoming[pair[0]]++
	}
	order := []int64{}
	for course, degree := range incoming {
		if degree == 0 {
			order = append(order, int64(course))
		}
	}
	for head := 0; head < len(order); head++ {
		for _, later := range followers[order[head]] {
			incoming[later]--
			if incoming[later] == 0 {
				order = append(order, later)
			}
		}
	}
	if int64(len(order)) != numCourses {
		return []int64{}
	}
	return order
}

func readEdges(numbers []int64, width int) [][]int64 {
	if len(numbers) < 1 || numbers[0] < 0 || numbers[0] > int64(len(numbers)) || numbers[0]*int64(width) != int64(len(numbers)-1) {
		panic("invalid edge framing")
	}
	edges := make([][]int64, numbers[0])
	for i := range edges {
		edges[i] = numbers[1+i*width : 1+(i+1)*width]
	}
	return edges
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
		if parsed[0] < 0 {
			panic("negative course count")
		}
		edges := readEdges(parsed[1:], 2)
		answer := findOrder(parsed[0], edges)
		fmt.Fprint(output, "R")
		for _, value := range answer {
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
