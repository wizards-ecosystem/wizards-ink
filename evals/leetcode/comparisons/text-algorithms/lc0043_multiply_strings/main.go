package main

import (
	"fmt"
	"os"
	"strconv"
	"strings"
	"unicode/utf8"
)

func multiplyStrings(left, right string) string {
	digits := make([]int, len(left)+len(right))
	for i := len(left) - 1; i >= 0; i-- {
		for j := len(right) - 1; j >= 0; j-- {
			value := int(left[i]-'0')*int(right[j]-'0') + digits[i+j+1]
			digits[i+j+1] = value % 10
			digits[i+j] += value / 10
		}
	}
	start := 0
	for start+1 < len(digits) && digits[start] == 0 {
		start++
	}
	out := make([]byte, len(digits)-start)
	for i, digit := range digits[start:] {
		out[i] = byte(digit) + '0'
	}
	return string(out)
}

func readStrings(values []int64) []string {
	if len(values) == 0 || values[0] < 0 || values[0] > int64(len(values)-1) {
		panic("invalid string count")
	}
	texts, at := make([]string, 0), 1
	for range int(values[0]) {
		if at >= len(values) {
			panic("missing scalar count")
		}
		length := values[at]
		at++
		if length < 0 || length > int64(len(values)-at) {
			panic("invalid scalar count")
		}
		characters := make([]rune, int(length))
		for i := range int(length) {
			value := values[at+i]
			if value < 0 || value > 0x10ffff || value >= 0xd800 && value <= 0xdfff {
				panic("invalid scalar")
			}
			characters[i] = rune(value)
		}
		texts = append(texts, string(characters))
		at += int(length)
	}
	if at != len(values) {
		panic("trailing input values")
	}
	return texts
}

func flattenStrings(texts []string) []int64 {
	values := []int64{int64(len(texts))}
	for _, text := range texts {
		values = append(values, int64(utf8.RuneCountInString(text)))
		for _, char := range text {
			values = append(values, int64(char))
		}
	}
	return values
}

func main() {
	if len(os.Args) != 2 {
		panic("usage: driver CASES")
	}
	raw, err := os.ReadFile(os.Args[1])
	if err != nil {
		panic(err)
	}
	for _, line := range strings.Split(strings.TrimSuffix(string(raw), "\n"), "\n") {
		fields := strings.Split(line, " ")
		values := make([]int64, len(fields))
		for i, token := range fields {
			value, err := strconv.ParseInt(token, 10, 64)
			if err != nil || strconv.FormatInt(value, 10) != token {
				panic("noncanonical integer input")
			}
			values[i] = value
		}
		if len(values) == 0 {
			panic("missing parameter")
		}
		parameter := values[0]
		texts := readStrings(values[1:])
		if parameter != 0 {
			panic("unused parameter")
		}
		if len(texts) != 2 {
			panic("wrong string count")
		}
		answer := multiplyStrings(texts[0], texts[1])
		flat := flattenStrings([]string{answer})[1:]
		parts := make([]string, len(flat)+1)
		parts[0] = "R"
		for i, value := range flat {
			parts[i+1] = strconv.FormatInt(value, 10)
		}
		if _, err := fmt.Println(strings.Join(parts, " ")); err != nil {
			panic(err)
		}
	}
}
