package main

import (
	"fmt"
	"log"
	"os"
	"strings"
)

func main() {
	pages, err := os.OpenRoot("pages")
	if err != nil {
		log.Fatal(err)
	}
	defer pages.Close()
	index, err := pages.ReadFile("index.txt")
	if err != nil {
		log.Fatal(err)
	}
	for name := range strings.Lines(string(index)) {
		name = strings.TrimSpace(name)
		text, err := pages.ReadFile(name)
		if err != nil {
			fmt.Printf("%s: refused\n", name)
			continue
		}
		words := strings.Split(strings.TrimSpace(string(text)), " ")
		fmt.Printf("%s: %d words\n", name, len(words))
	}
}
