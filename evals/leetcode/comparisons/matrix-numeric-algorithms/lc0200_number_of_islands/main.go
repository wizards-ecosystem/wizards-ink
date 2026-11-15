package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func numIslands(grid [][]byte) int64 {
	rows, columns := len(grid), len(grid[0])
	sea := make([][]byte, rows)
	for r := range grid {
		sea[r] = append([]byte(nil), grid[r]...)
	}
	var count int64
	for r := range rows {
		for c := range columns {
			if sea[r][c] != '1' {
				continue
			}
			count++
			sea[r][c] = '0'
			stack := [][2]int{{r, c}}
			for len(stack) > 0 {
				point := stack[len(stack)-1]
				stack = stack[:len(stack)-1]
				for _, step := range [][2]int{{-1, 0}, {1, 0}, {0, -1}, {0, 1}} {
					y, x := point[0]+step[0], point[1]+step[1]
					if y >= 0 && y < rows && x >= 0 && x < columns && sea[y][x] == '1' {
						sea[y][x] = '0'
						stack = append(stack, [2]int{y, x})
					}
				}
			}
		}
	}
	return count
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
		matrix := make([][]byte, int(rows))
		for r := range int(rows) {
			matrix[r] = make([]byte, int(cols))
			for c := range int(cols) {
				value := numbers[2+r*int(cols)+c]
				if value != 0 && value != 1 {
					panic("binary cell")
				}
				matrix[r][c] = byte(value) + 48
			}
		}
		if parameter != 0 {
			panic("unused parameter")
		}
		answer := numIslands(matrix)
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
