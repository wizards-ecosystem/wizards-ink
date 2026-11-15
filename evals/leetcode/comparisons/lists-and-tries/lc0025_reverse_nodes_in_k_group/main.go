package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

type ListNode struct {
	Val  int64
	Next *ListNode
}

func reverseKGroup(head *ListNode, k int) *ListNode {
	dummy := &ListNode{Next: head}
	tail := dummy
	for {
		probe := tail
		for i := 0; i < k; i++ {
			probe = probe.Next
			if probe == nil {
				return dummy.Next
			}
		}
		start, rest := tail.Next, probe.Next
		previous, current := rest, start
		for current != rest {
			current.Next, previous, current = previous, current, current.Next
		}
		tail.Next, tail = previous, start
	}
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
		k, numbers := int(parsed[0]), parsed[1:]
		values, cursor := readVector(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		head := build(values)
		answer := reverseKGroup(head, k)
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
