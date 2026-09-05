// WZAUDIT: bench bfs_grid twin (Go). Same LCG walls, a slice-backed queue of cells, same
// neighbor order, same checksum line as main.wzi.
package main

import "fmt"

func nextState(state int) int {
	return (state * 48271) % 2147483647
}

type cell struct {
	r int
	c int
}

func main() {
	rows := 1500
	cols := 1500
	modulus := 1_000_000_007
	wall := make([][]bool, rows)
	for r := range wall {
		wall[r] = make([]bool, cols)
	}
	state := 12345
	for r := 0; r < rows; r++ {
		for c := 0; c < cols; c++ {
			state = nextState(state)
			wall[r][c] = state%100 < 30
		}
	}
	wall[0][0] = false
	dist := make([][]int, rows)
	for r := range dist {
		dist[r] = make([]int, cols)
		for c := range dist[r] {
			dist[r][c] = -1
		}
	}
	queue := make([]cell, 0, 1024)
	head := 0
	dist[0][0] = 0
	queue = append(queue, cell{0, 0})
	reached := 0
	checksum := 0
	for head < len(queue) {
		cur := queue[head]
		head++
		r := cur.r
		c := cur.c
		d := dist[r][c]
		reached++
		checksum = (checksum*31 + d) % modulus
		if r > 0 && !wall[r-1][c] && dist[r-1][c] == -1 {
			dist[r-1][c] = d + 1
			queue = append(queue, cell{r - 1, c})
		}
		if r+1 < rows && !wall[r+1][c] && dist[r+1][c] == -1 {
			dist[r+1][c] = d + 1
			queue = append(queue, cell{r + 1, c})
		}
		if c > 0 && !wall[r][c-1] && dist[r][c-1] == -1 {
			dist[r][c-1] = d + 1
			queue = append(queue, cell{r, c - 1})
		}
		if c+1 < cols && !wall[r][c+1] && dist[r][c+1] == -1 {
			dist[r][c+1] = d + 1
			queue = append(queue, cell{r, c + 1})
		}
	}
	fmt.Printf("bfs_grid reached=%d checksum=%d\n", reached, checksum)
}
