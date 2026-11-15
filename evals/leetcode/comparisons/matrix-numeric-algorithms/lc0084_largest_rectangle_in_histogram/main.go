package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func largestRectangle(heights []int64) int64 {
	rising := make([]int, 0)
	var best int64
	for right := 0; right <= len(heights); right++ {
		var height int64
		if right < len(heights) {
			height = heights[right]
		}
		for len(rising) > 0 && heights[rising[len(rising)-1]] >= height {
			top := rising[len(rising)-1]
			rising = rising[:len(rising)-1]
			left := -1
			if len(rising) > 0 {
				left = rising[len(rising)-1]
			}
			best = max(best, heights[top]*int64(right-left-1))
		}
		rising = append(rising, right)
	}
	return best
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
		if len(numbers) < 1 || numbers[0] < 0 || numbers[0] > int64(len(numbers)-1) {
			panic("vector count")
		}
		count := int(numbers[0])
		values := numbers[1 : 1+count]
		if len(numbers) != 1+count {
			panic("trailing values")
		}
		if parameter != 0 {
			panic("unused parameter")
		}
		answer := largestRectangle(values)
		flat := []int64{answer}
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
