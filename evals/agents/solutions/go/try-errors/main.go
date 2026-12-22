package main

import (
	"bufio"
	"fmt"
	"os"
	"strconv"
	"strings"
)

type NotANumber struct {
	Line int
	Text string
}

func (e NotANumber) Error() string {
	return fmt.Sprintf("line %d: not a number: %s", e.Line, e.Text)
}

func parseLine(number int, text string) (int, error) {
	value, err := strconv.Atoi(strings.TrimSpace(text))
	if err != nil {
		return 0, NotANumber{number, text}
	}
	return value, nil
}

func sumLines(lines *bufio.Scanner) (int, error) {
	total := 0
	for number := 1; lines.Scan(); number++ {
		value, err := parseLine(number, lines.Text())
		if err != nil {
			return 0, err
		}
		total += value
	}
	return total, lines.Err()
}

func main() {
	total, err := sumLines(bufio.NewScanner(os.Stdin))
	if err != nil {
		fmt.Println(err)
		os.Exit(1)
	}
	fmt.Printf("sum: %d\n", total)
}
