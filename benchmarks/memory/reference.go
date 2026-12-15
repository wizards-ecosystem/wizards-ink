package main

import (
	"encoding/json"
	"fmt"
	"os"
	"runtime"
	"strconv"
	"time"
)

type report struct {
	Implementation string `json:"implementation"`
	ElapsedNS      int64  `json:"elapsed_ns"`
	Iterations     int64  `json:"iterations"`
	Output         string `json:"output"`
}

type node struct {
	value       int64
	left, right *node
}

func build(depth int, seed int64) *node {
	if depth == 0 {
		return nil
	}
	return &node{
		value: seed,
		left:  build(depth-1, seed*2),
		right: build(depth-1, seed*2+1),
	}
}

func sum(root *node) int64 {
	if root == nil {
		return 0
	}
	return root.value + sum(root.left) + sum(root.right)
}

func allocChurn() int64 {
	var total int64
	for round := int64(0); round < 200; round++ {
		total += sum(build(10, round+1))
	}
	return total
}

func cowUnique() int64 {
	values := make([]int64, 4096)
	for i := range values {
		values[i] = int64(i)
	}
	var total int64
	for i := int64(0); i < 500000; i++ {
		at := i % 4096
		values[at] = values[at] + i + benchSalt
		total += values[(at*17+3)%4096]
	}
	return total
}

func cowShared() int64 {
	values := make([]int64, 2048)
	for i := range values {
		values[i] = int64(i)
	}
	var total int64
	for i := int64(0); i < 5000; i++ {
		snapshot := values
		next := make([]int64, len(values))
		copy(next, values)
		values = next
		at := i % 2048
		values[at] = snapshot[at] + i + benchSalt
		total += snapshot[(at*17+3)%2048]
	}
	return total
}

func greenFanout() int64 {
	values := make([]int64, 100000)
	ready := make(chan struct{}, 100000)
	for i := range values {
		go func() {
			values[i] = int64(i + 1)
			ready <- struct{}{}
		}()
	}
	for range values {
		<-ready
	}
	for i := range values {
		go func() {
			_ = i + 1
			ready <- struct{}{}
		}()
	}
	for range values {
		<-ready
	}
	var total int64
	for _, value := range values {
		total += value
	}
	return total
}

type link struct {
	next *link
}

func deepDrop() int64 {
	root := &link{}
	for range 1000000 {
		root = &link{next: root}
	}
	if root.next == nil {
		panic("missing link")
	}
	root = nil
	runtime.GC()
	var total int64
	for i := int64(0); i < 100000; i++ {
		total += i
	}
	return total
}

type cell struct {
	first, second, third int64
}

var cellSink *cell
var benchSalt int64

func frameReuse() int64 {
	var total int64
	for i := int64(0); i < 1000000; i++ {
		value := &cell{first: i, second: i + 1, third: i + 2}
		total += value.second
		cellSink = value
	}
	cellSink = nil
	return total
}

func listMapChurn() int64 {
	var total int64
	for round := int64(0); round < 1000; round++ {
		values := make([]int64, 0, 256)
		table := make(map[int64]int64, 256)
		for i := int64(0); i < 256; i++ {
			value := round + i
			values = append(values, value)
			table[i] = value
		}
		total += values[255] + table[255]
	}
	return total
}

func workload(name string) func() int64 {
	switch name {
	case "alloc_churn":
		return allocChurn
	case "cow_unique":
		return cowUnique
	case "cow_shared":
		return cowShared
	case "green_fanout":
		return greenFanout
	case "deep_drop":
		return deepDrop
	case "frame_reuse":
		return frameReuse
	case "list_map_churn":
		return listMapChurn
	default:
		panic("unknown workload: " + name)
	}
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: reference <workload>")
	}
	runtime.GOMAXPROCS(1)
	salt := os.Getenv("WIZZY_BENCH_SALT")
	if salt == "" {
		salt = "1"
	}
	var err error
	benchSalt, err = strconv.ParseInt(salt, 10, 64)
	if err != nil {
		panic(err)
	}
	run := workload(os.Args[1])
	run()
	runtime.GC()
	started := time.Now()
	var result int64
	var iterations int64
	for {
		result = run()
		iterations++
		if time.Since(started) >= 250*time.Millisecond {
			break
		}
	}
	elapsed := time.Since(started) / time.Duration(iterations)
	encoded, err := json.Marshal(report{
		Implementation: "go",
		ElapsedNS:      elapsed.Nanoseconds(),
		Iterations:     iterations,
		Output:         fmt.Sprintf("%d\n", result),
	})
	if err != nil {
		panic(err)
	}
	fmt.Println(string(encoded))
}
