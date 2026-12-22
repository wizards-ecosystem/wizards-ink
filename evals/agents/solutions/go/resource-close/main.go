package main

import "fmt"

type Transaction struct {
	name     string
	balance  int
	complete bool
}

func Begin(name string, balance int) *Transaction {
	fmt.Printf("begin %s\n", name)
	return &Transaction{name: name, balance: balance}
}

func (t *Transaction) Apply(amount int) error {
	if t.balance+amount < 0 {
		return fmt.Errorf("short by %d", -(t.balance + amount))
	}
	t.balance += amount
	return nil
}

func (t *Transaction) End() {
	if t.complete {
		fmt.Printf("commit %s at %d\n", t.name, t.balance)
	} else {
		fmt.Printf("rollback %s\n", t.name)
	}
}

func transfer(name string, balance int, amounts []int) (int, error) {
	tx := Begin(name, balance)
	defer tx.End()
	for _, amount := range amounts {
		if err := tx.Apply(amount); err != nil {
			return 0, err
		}
	}
	tx.complete = true
	return tx.balance, nil
}

func main() {
	balance := 100
	for _, t := range []struct {
		name    string
		amounts []int
	}{
		{"rent", []int{-30, 20}},
		{"trip", []int{-60, -50, 40}},
	} {
		left, err := transfer(t.name, balance, t.amounts)
		if err != nil {
			fmt.Printf("%s failed: %v\n", t.name, err)
			continue
		}
		balance = left
		fmt.Printf("%s left %d\n", t.name, left)
	}
	fmt.Printf("balance %d\n", balance)
}
