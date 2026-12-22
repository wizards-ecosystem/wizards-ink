package main

import (
	"errors"
	"fmt"
)

type Connection struct {
	name string
	sent []string
}

func Open(name string) (*Connection, error) {
	if name == "" {
		return nil, errors.New("no name")
	}
	fmt.Printf("opened %s\n", name)
	return &Connection{name: name}, nil
}

func (c *Connection) Send(message string) error {
	if message == "" {
		return fmt.Errorf("empty message on %s", c.name)
	}
	c.sent = append(c.sent, message)
	return nil
}

func (c *Connection) Close() {
	fmt.Printf("closed %s after %d messages\n", c.name, len(c.sent))
}

func session(name string, messages []string) (int, error) {
	conn, err := Open(name)
	if err != nil {
		return 0, err
	}
	defer conn.Close()
	for _, message := range messages {
		if err := conn.Send(message); err != nil {
			return 0, err
		}
	}
	return len(conn.sent), nil
}

func report(name string, messages ...string) {
	count, err := session(name, messages)
	if err != nil {
		fmt.Printf("%s failed: %v\n", name, err)
		return
	}
	fmt.Printf("%s sent %d\n", name, count)
}

func main() {
	report("good", "hi", "there")
	report("bad", "hi", "", "never")
}
