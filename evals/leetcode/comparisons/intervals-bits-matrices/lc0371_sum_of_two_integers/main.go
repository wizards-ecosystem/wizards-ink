package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

func getSum(a int32, b int32) int32 {
	for b != 0 {
		a, b = a^b, (a&b)<<1
	}
	return a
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
		if parsed[0] != 0 || len(parsed) != 3 {
			panic("expected a zero parameter and two integers")
		}
		a, b := int32(parsed[1]), int32(parsed[2])
		if int64(a) != parsed[1] || int64(b) != parsed[2] {
			panic("input outside int32")
		}
		answer := getSum(a, b)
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
