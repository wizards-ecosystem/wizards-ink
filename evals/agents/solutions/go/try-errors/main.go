package main

import (
	"bufio"
	"fmt"
	"os"
	"regexp"
	"strconv"
)

var duration = regexp.MustCompile(`^(\d+):([0-5]\d)$`)

type BadDuration struct {
	Line int
	Text string
}

func (e BadDuration) Error() string {
	return fmt.Sprintf("line %d: bad duration: %s", e.Line, e.Text)
}

func parseLine(number int, text string) (int, error) {
	parts := duration.FindStringSubmatch(text)
	if parts == nil {
		return 0, BadDuration{number, text}
	}
	minutes, err := strconv.Atoi(parts[1])
	if err != nil {
		return 0, BadDuration{number, text}
	}
	seconds, err := strconv.Atoi(parts[2])
	if err != nil {
		return 0, BadDuration{number, text}
	}
	return minutes*60 + seconds, nil
}

func total(lines *bufio.Scanner) (int, error) {
	sum := 0
	for number := 1; lines.Scan(); number++ {
		seconds, err := parseLine(number, lines.Text())
		if err != nil {
			return 0, err
		}
		sum += seconds
	}
	return sum, lines.Err()
}

func main() {
	sum, err := total(bufio.NewScanner(os.Stdin))
	if err != nil {
		fmt.Println(err)
		os.Exit(1)
	}
	fmt.Printf("total: %d seconds\n", sum)
}
