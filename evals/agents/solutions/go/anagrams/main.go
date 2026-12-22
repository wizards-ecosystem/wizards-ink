package main

import (
	"bufio"
	"cmp"
	"fmt"
	"log"
	"os"
	"slices"
	"strings"
)

func letters(word string) string {
	sorted := []rune(strings.ToLower(word))
	slices.Sort(sorted)
	return string(sorted)
}

func main() {
	groups := map[string][]string{}
	words := bufio.NewScanner(os.Stdin)
	for words.Scan() {
		word := words.Text()
		groups[letters(word)] = append(groups[letters(word)], word)
	}
	if err := words.Err(); err != nil {
		log.Fatal(err)
	}
	var found [][]string
	for _, group := range groups {
		if len(group) > 1 {
			found = append(found, group)
		}
	}
	slices.SortFunc(found, func(a, b []string) int {
		return cmp.Or(cmp.Compare(len(b), len(a)), cmp.Compare(a[0], b[0]))
	})
	for _, group := range found {
		fmt.Println(strings.Join(group, " "))
	}
}
