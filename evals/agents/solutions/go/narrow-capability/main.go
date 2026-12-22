package main

import (
	"fmt"
	"log"
	"os"
	"strings"
)

func main() {
	data, err := os.OpenRoot("data")
	if err != nil {
		log.Fatal(err)
	}
	defer data.Close()
	notes, err := data.ReadFile("notes.txt")
	if err != nil {
		log.Fatal(err)
	}
	words := strings.Split(strings.TrimSpace(string(notes)), " ")
	fmt.Printf("notes.txt has %d words\n", len(words))
	if _, err := data.ReadFile("../outside.txt"); err != nil {
		fmt.Println("outside.txt is out of reach")
	} else {
		fmt.Println("escaped the directory")
	}
}
