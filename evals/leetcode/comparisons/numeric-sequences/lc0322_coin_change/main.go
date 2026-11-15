package main

import (
	"fmt"
	"os"
	"strconv"
	"strings"
)

func coinChange(numbers []int64, amount int64) (int64, bool) {
	if amount < 0 {
		return 0, false
	}
	fewest := make([]int64, int(amount)+1)
	for index := 1; index < len(fewest); index++ {
		fewest[index] = -1
	}
	for total := int64(1); total <= amount; total++ {
		best := int64(-1)
		for _, coin := range numbers {
			if coin <= total && fewest[total-coin] >= 0 {
				candidate := fewest[total-coin] + 1
				if best < 0 || candidate < best {
					best = candidate
				}
			}
		}
		fewest[total] = best
	}
	return fewest[amount], fewest[amount] >= 0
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
		answer, found := coinChange(numbers, parameter)
		if !found {
			if _, err := fmt.Println("R none"); err != nil {
				panic(err)
			}
			continue
		}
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
