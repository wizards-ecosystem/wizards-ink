// A wide table has to scroll inside its own box, and a scrollable box has to be
// reachable from the keyboard (WCAG 2.1.1). Putting the overflow on the table itself
// costs its table semantics in assistive technology, so a focusable wrapper carries
// both instead.
export default function tableScroll() {
  return {
    name: "table-scroll",
    element: {
      filter: ["table"],
      visit(node, ctx) {
        ctx.wrapNode(node, {
          type: "element",
          tagName: "div",
          properties: { className: ["table-scroll"], tabIndex: 0 },
          children: [],
        });
      },
    },
  };
}
