package main

import (
	"bufio"
	"fmt"
	"os"
	"slices"
	"strconv"
	"strings"
)

func findItinerary(tickets [][]string) []string {
	ordered := slices.Clone(tickets)
	slices.SortFunc(ordered, func(a, b []string) int { return -slices.Compare(a, b) })
	departures := map[string][]string{}
	for _, ticket := range ordered {
		departures[ticket[0]] = append(departures[ticket[0]], ticket[1])
	}
	route, stack := []string{}, []string{"JFK"}
	for len(stack) > 0 {
		airport := stack[len(stack)-1]
		if waiting := departures[airport]; len(waiting) > 0 {
			departures[airport] = waiting[:len(waiting)-1]
			stack = append(stack, waiting[len(waiting)-1])
		} else {
			route = append(route, airport)
			stack = stack[:len(stack)-1]
		}
	}
	slices.Reverse(route)
	return route
}

func readTickets(numbers []int64) [][]string {
	if len(numbers) < 1 || numbers[0] < 0 || numbers[0] > int64(len(numbers)) || int64(len(numbers)) != 1+6*numbers[0] {
		panic("invalid ticket framing")
	}
	letters := make([]rune, len(numbers)-1)
	for i := range letters {
		letters[i] = rune(numbers[1+i])
	}
	tickets := make([][]string, numbers[0])
	for i := range tickets {
		tickets[i] = []string{string(letters[6*i : 6*i+3]), string(letters[6*i+3 : 6*i+6])}
	}
	return tickets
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
		tickets := readTickets(parsed[1:])
		answer := findItinerary(tickets)
		fmt.Fprintf(output, "R %d", len(answer))
		for _, name := range answer {
			for _, letter := range name {
				fmt.Fprintf(output, " %d", letter)
			}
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
