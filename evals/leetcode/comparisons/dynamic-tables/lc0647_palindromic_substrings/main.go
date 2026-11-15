package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

func countSubstrings(s string) int64 {
	n := len(s)
	var count int64
	for centre := 0; centre < 2*n-1; centre++ {
		left, right := centre/2, centre/2+centre%2
		for left >= 0 && right < n && s[left] == s[right] {
			count++
			left--
			right++
		}
	}
	return count
}

func readString(values []int64, cursor int) (string, int) {
	if cursor >= len(values) {
		panic("missing string count")
	}
	size := values[cursor]
	cursor++
	if size < 0 || size > int64(len(values)-cursor) {
		panic("invalid string count")
	}
	characters := make([]rune, size)
	for i := range characters {
		characters[i] = rune(values[cursor+i])
	}
	return string(characters), cursor + int(size)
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
		s, cursor := readString(numbers, 0)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		answer := countSubstrings(s)
		fmt.Fprintf(output, "R %d\n", answer)
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}
