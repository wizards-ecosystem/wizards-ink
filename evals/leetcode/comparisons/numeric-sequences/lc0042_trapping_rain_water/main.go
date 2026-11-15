package main

import (
	"fmt"
	"os"
	"strconv"
	"strings"
)

func trap(numbers []int64) int64 {
	low, high := 0, len(numbers)-1
	var leftMax, rightMax, water int64
	for low < high {
		if numbers[low] < numbers[high] {
			leftMax = max(leftMax, numbers[low])
			water += leftMax - numbers[low]
			low++
		} else {
			rightMax = max(rightMax, numbers[high])
			water += rightMax - numbers[high]
			high--
		}
	}
	return water
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: driver CASES")
	}
	text, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	rows := strings.Split(strings.TrimSuffix(string(text), "\n"), "\n")
	for _, line := range rows {
		fields := strings.Fields(line)
		if len(fields) == 0 {
			panic("empty input row")
		}
		parameter, err := strconv.ParseInt(fields[0], 10, 64)
		if err != nil {
			panic(err)
		}
		numbers := make([]int64, len(fields)-1)
		for i, token := range fields[1:] {
			value, err := strconv.ParseInt(token, 10, 64)
			if err != nil {
				panic(err)
			}
			numbers[i] = value
		}
		if parameter != 0 {
			panic("unused parameter must be zero")
		}
		answer := trap(numbers)
		flat := []int64{answer}
		parts := make([]string, len(flat))
		for i, value := range flat {
			parts[i] = strconv.FormatInt(value, 10)
		}
		if len(parts) == 0 {
			if _, err := fmt.Println("R"); err != nil {
				panic(err)
			}
		} else {
			if _, err := fmt.Println("R " + strings.Join(parts, " ")); err != nil {
				panic(err)
			}
		}
	}
}
