"""WZAUDIT: the one size rule the qualification record applies to every language."""

import unittest

import source_size

PYTHON = '''import sys


class ListNode:
    def __init__(self, val=0, next=None):
        self.val = val
        self.next = next


def reverse_list(head):
    # walk once
    previous = None
    while head:
        head.next, previous, head = previous, head, head.next
    return previous


def build(values):
    head = None
    for value in reversed(values):
        head = ListNode(value, head)
    return head


def main():
    print(reverse_list(build([1, 2])))
'''

GO = '''package main

import "fmt"

type ListNode struct {
	Val  int64
	Next *ListNode
}

func (node *ListNode) last() *ListNode {
	for node.Next != nil {
		node = node.Next
	}
	return node
}

func reverseList(head *ListNode) *ListNode {
	var previous *ListNode
	for head != nil {
		head.Next, previous, head = previous, head, head.Next
	}
	return previous
}

func main() {
	fmt.Println(reverseList(nil))
}
'''

RUST = '''#[cfg(allocation_observer)]
mod allocation_observer;

#[derive(PartialEq)]
struct ListNode {
    val: i64,
    next: Option<Box<ListNode>>,
}

impl ListNode {
    fn new(val: i64) -> Self {
        ListNode { val, next: None }
    }
}

fn reverse_list(
    head: Option<Box<ListNode>>,
) -> Option<Box<ListNode>> {
    let (mut previous, mut current) = (None, head);
    while let Some(mut node) = current {
        current = node.next.take();
        node.next = previous;
        previous = Some(node);
    }
    previous
}

fn main() {
    let _ = reverse_list(Some(Box::new(ListNode::new(1))));
}
'''

WIZZY = '''import std.env

enum ListNode {
    End
    Node(Int, ListNode)
}

fn reverse(head: ListNode) -> ListNode {
    var reversed = ListNode.End
    var rest = head
    while let Node(value, next) = rest {
        reversed = Node(value, reversed)
        rest = next
    }
    reversed
}

// a comment between declarations belongs to the region above

fn main() uses env {
}
'''


class SolverRegionTests(unittest.TestCase):
    def test_python_counts_the_solver_and_the_types_it_names(self):
        lines, chosen = source_size.solver_lines(PYTHON, "py", ["reverse_list"])
        self.assertEqual(chosen, ["reverse_list"])
        self.assertEqual(source_size.measure(PYTHON, "py", ["reverse_list"])["solver_source_lines"], 5)
        self.assertEqual(source_size.solver_lines(PYTHON, "py", ["build"])[1], ["ListNode", "build"])

    def test_go_includes_methods_of_an_included_type_and_multiline_blocks(self):
        _, chosen = source_size.solver_lines(GO, "go", ["reverseList"])
        self.assertEqual(chosen, ["ListNode", "last", "reverseList"])
        self.assertEqual(source_size.measure(GO, "go", ["reverseList"])["solver_source_lines"], 17)

    def test_rust_follows_attributes_impls_and_wrapped_signatures(self):
        _, chosen = source_size.solver_lines(RUST, "rs", ["reverse_list"])
        self.assertEqual(chosen, ["ListNode", "impl ListNode", "reverse_list"])
        self.assertEqual(source_size.measure(RUST, "rs", ["reverse_list"])["solver_source_lines"], 21)

    def test_wizzy_counts_bound_regions_without_comments(self):
        _, chosen = source_size.solver_lines(WIZZY, "wzi", ["reverse"])
        self.assertEqual(chosen, ["ListNode", "reverse"])
        self.assertEqual(source_size.measure(WIZZY, "wzi", ["reverse"]),
                         {"solver_source_lines": 13, "other_source_lines": 3})

    def test_an_unknown_solver_name_is_refused(self):
        with self.assertRaises(ValueError):
            source_size.solver_lines(PYTHON, "py", ["reverse"])


if __name__ == "__main__":
    unittest.main()
