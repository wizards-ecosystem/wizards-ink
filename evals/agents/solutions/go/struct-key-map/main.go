package main

import (
	"bufio"
	"fmt"
	"log"
	"os"
	"strings"
)

type Date struct{ Month, Day int }

func main() {
	people := map[Date][]string{}
	var order []Date
	lines := bufio.NewScanner(os.Stdin)
	for lines.Scan() {
		var name string
		var date Date
		if _, err := fmt.Sscanf(lines.Text(), "%s %d-%d", &name, &date.Month, &date.Day); err != nil {
			log.Fatal(err)
		}
		if people[date] == nil {
			order = append(order, date)
		}
		people[date] = append(people[date], name)
	}
	if err := lines.Err(); err != nil {
		log.Fatal(err)
	}
	for _, date := range order {
		fmt.Printf("%d-%d: %s\n", date.Month, date.Day, strings.Join(people[date], ", "))
	}
}
