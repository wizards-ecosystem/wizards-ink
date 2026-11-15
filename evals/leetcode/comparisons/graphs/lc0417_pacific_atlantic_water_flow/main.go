package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

func pacificAtlantic(heights [][]int64) [][2]int {
	rows, cols := len(heights), len(heights[0])
	pacific, atlantic := [][2]int{}, [][2]int{}
	for r := range rows {
		pacific = append(pacific, [2]int{r, 0})
		atlantic = append(atlantic, [2]int{r, cols - 1})
	}
	for c := range cols {
		pacific = append(pacific, [2]int{0, c})
		atlantic = append(atlantic, [2]int{rows - 1, c})
	}
	toPacific, toAtlantic := uphillReach(heights, pacific), uphillReach(heights, atlantic)
	both := [][2]int{}
	for r := range rows {
		for c := range cols {
			if toPacific[r][c] && toAtlantic[r][c] {
				both = append(both, [2]int{r, c})
			}
		}
	}
	return both
}

func uphillReach(heights [][]int64, shore [][2]int) [][]bool {
	rows, cols := len(heights), len(heights[0])
	reached := make([][]bool, rows)
	for r := range reached {
		reached[r] = make([]bool, cols)
	}
	stack := [][2]int{}
	for _, cell := range shore {
		if !reached[cell[0]][cell[1]] {
			reached[cell[0]][cell[1]] = true
			stack = append(stack, cell)
		}
	}
	for len(stack) > 0 {
		cell := stack[len(stack)-1]
		stack = stack[:len(stack)-1]
		for _, step := range [4][2]int{{-1, 0}, {1, 0}, {0, -1}, {0, 1}} {
			y, x := cell[0]+step[0], cell[1]+step[1]
			if y >= 0 && y < rows && x >= 0 && x < cols && !reached[y][x] && heights[y][x] >= heights[cell[0]][cell[1]] {
				reached[y][x] = true
				stack = append(stack, [2]int{y, x})
			}
		}
	}
	return reached
}

func readGrid(numbers []int64) [][]int64 {
	if len(numbers) < 2 {
		panic("missing grid dimensions")
	}
	rows, cols := numbers[0], numbers[1]
	if rows <= 0 || cols <= 0 || rows > int64(len(numbers)) || cols > int64(len(numbers)) || rows*cols != int64(len(numbers)-2) {
		panic("invalid grid dimensions")
	}
	grid := make([][]int64, rows)
	for r := range grid {
		grid[r] = numbers[2+r*int(cols) : 2+(r+1)*int(cols)]
	}
	return grid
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
		grid := readGrid(parsed[1:])
		answer := pacificAtlantic(grid)
		fmt.Fprintf(output, "R %d", len(answer))
		for _, cell := range answer {
			fmt.Fprintf(output, " %d %d", cell[0], cell[1])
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
