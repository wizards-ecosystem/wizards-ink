package main

import "fmt"

type Report interface{ report() }

type Clear struct{}
type Rain struct{ Millimetres int }
type Snow struct{ Centimetres int }

func (Clear) report() {}
func (Rain) report()  {}
func (Snow) report()  {}

func advice(report Report) string {
	switch r := report.(type) {
	case Clear:
		return "sunglasses"
	case Rain:
		if r.Millimetres < 10 {
			return "umbrella"
		}
		return "raincoat"
	case Snow:
		return fmt.Sprintf("boots, %d cm", r.Centimetres)
	default:
		panic(fmt.Sprintf("unknown report %T", report))
	}
}

func main() {
	for _, report := range []Report{Clear{}, Rain{4}, Rain{25}, Snow{12}} {
		fmt.Println(advice(report))
	}
}
