package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func squaredDigits(number int64) int64 {
	var total int64
	for number > 0 {
		digit := number % 10
		total += digit * digit
		number /= 10
	}
	return total
}

func happy(number int64) bool {
	slow, fast := number, number
	for {
		slow = squaredDigits(slow)
		fast = squaredDigits(squaredDigits(fast))
		if slow == fast {
			return slow == 1
		}
	}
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
	output := bufio.NewWriter(os.Stdout)
	index := 0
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
		if len(numbers) != 0 {
			panic("unexpected scalar payload")
		}
		answer := happy(parameter)
		var value int64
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
