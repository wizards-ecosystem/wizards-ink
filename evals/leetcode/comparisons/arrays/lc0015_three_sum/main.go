package main

import (
	"fmt"
	"os"
	"sort"
	"strconv"
	"strings"
)

func threeSum(numbers []int64) [][3]int64 {
	xs := append([]int64(nil), numbers...)
	sort.Slice(xs, func(i, j int) bool { return xs[i] < xs[j] })
	triples := make([][3]int64, 0)
	for i, value := range xs {
		if value > 0 {
			break
		}
		if i > 0 && value == xs[i-1] {
			continue
		}
		lo, hi := i+1, len(xs)-1
		for lo < hi {
			total := value + xs[lo] + xs[hi]
			if total < 0 {
				lo++
			} else if total > 0 {
				hi--
			} else {
				triples = append(triples, [3]int64{value, xs[lo], xs[hi]})
				lo++
				hi--
				for lo < hi && xs[lo] == xs[lo-1] {
					lo++
				}
				for lo < hi && xs[hi] == xs[hi+1] {
					hi--
				}
			}
		}
	}
	return triples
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
		answer := threeSum(numbers)
		flat := make([]int64, 0, len(answer)*3)
		for _, triple := range answer {
			flat = append(flat, triple[:]...)
		}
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
