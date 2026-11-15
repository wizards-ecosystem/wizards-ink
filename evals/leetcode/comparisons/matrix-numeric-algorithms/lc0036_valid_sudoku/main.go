package main

import (
	"bufio"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"strings"
)

func validSudoku(board [][]byte) bool {
	type key struct {
		unit  int
		digit byte
	}
	rows, columns, boxes := make(map[key]bool), make(map[key]bool), make(map[key]bool)
	for r, row := range board {
		for c, cell := range row {
			if cell == '.' {
				continue
			}
			a, b, d := key{r, cell}, key{c, cell}, key{r/3*3 + c/3, cell}
			if rows[a] || columns[b] || boxes[d] {
				return false
			}
			rows[a], columns[b], boxes[d] = true, true, true
		}
	}
	return true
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
				if value != 46 && (value < 49 || value > 57) {
					panic("Sudoku cell")
				}
				matrix[r][c] = byte(value)
			}
		}
		if parameter != 0 {
			panic("unused parameter")
		}
		answer := validSudoku(matrix)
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
