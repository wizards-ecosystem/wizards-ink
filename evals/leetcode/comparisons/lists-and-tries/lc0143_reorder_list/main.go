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

func reorderList(head *ListNode) {
	slow, fast := head, head
	for fast.Next != nil && fast.Next.Next != nil {
		slow, fast = slow.Next, fast.Next.Next
	}
	var previous *ListNode
	current := slow.Next
	slow.Next = nil
	for current != nil {
		current.Next, previous, current = previous, current, current.Next
	}
	first, second := head, previous
	for second != nil {
		firstNext, secondNext := first.Next, second.Next
		first.Next, second.Next = second, firstNext
		first, second = firstNext, secondNext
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
		if parsed[0] != 0 {
			panic("unused parameter must be zero")
		}
		numbers := parsed[1:]
		values, cursor := readVector(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		head := build(values)
		reorderList(head)
		fmt.Fprint(output, "R")
		for node := head; node != nil; node = node.Next {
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
