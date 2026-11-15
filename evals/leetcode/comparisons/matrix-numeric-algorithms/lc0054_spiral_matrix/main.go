package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func spiralOrder(matrix [][]int64) []int64 {
	top, bottom, left, right := 0, len(matrix), 0, len(matrix[0])
	answer := make([]int64, 0)
	for top < bottom && left < right {
		for c := left; c < right; c++ {
			answer = append(answer, matrix[top][c])
		}
		top++
		for r := top; r < bottom; r++ {
			answer = append(answer, matrix[r][right-1])
		}
		right--
		if top < bottom {
			for c := right - 1; c >= left; c-- {
				answer = append(answer, matrix[bottom-1][c])
			}
			bottom--
		}
		if left < right {
			for r := bottom - 1; r >= top; r-- {
				answer = append(answer, matrix[r][left])
			}
			left++
		}
	}
	return answer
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
		if len(numbers) < 2 {
			panic("dimensions")
		}
		rows, cols := numbers[0], numbers[1]
		if rows <= 0 || cols <= 0 || rows > int64(len(numbers)-2) || cols > int64(len(numbers)-2) || rows*cols != int64(len(numbers)-2) {
			panic("invalid matrix dimensions")
		}
		matrix := make([][]int64, int(rows))
		for r := range int(rows) {
			matrix[r] = make([]int64, int(cols))
			for c := range int(cols) {
				value := numbers[2+r*int(cols)+c]
				matrix[r][c] = value
			}
		}
		if parameter != 0 {
			panic("unused parameter")
		}
		answer := spiralOrder(matrix)
		flat := answer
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
