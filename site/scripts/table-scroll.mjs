// Overflow on the table itself costs its table semantics in assistive technology,
// and a scrollable box has to be reachable from the keyboard (WCAG 2.1.1).
export default {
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
