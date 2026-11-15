package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

func isMatch(s string, p string) bool {
	matches := make([][]bool, len(s)+1)
	for i := range matches {
		matches[i] = make([]bool, len(p)+1)
	}
	matches[len(s)][len(p)] = true
	for i := len(s); i >= 0; i-- {
		for j := len(p) - 1; j >= 0; j-- {
			first := i < len(s) && (p[j] == s[i] || p[j] == '.')
			if j+1 < len(p) && p[j+1] == '*' {
				matches[i][j] = matches[i][j+2] || first && matches[i+1][j]
			} else {
				matches[i][j] = first && matches[i+1][j+1]
			}
		}
	}
	return matches[0][0]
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
		p, cursor := readString(numbers, cursor)
		if cursor != len(numbers) {
			panic("trailing vector payload")
		}
		answer := isMatch(s, p)
		if answer {
			fmt.Fprintln(output, "R 1")
		} else {
			fmt.Fprintln(output, "R 0")
		}
		index++
	}
	if err := scanner.Err(); err != nil {
		panic(err)
	}
	if err := output.Flush(); err != nil {
		panic(err)
	}
}
