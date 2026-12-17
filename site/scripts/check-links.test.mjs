import assert from "node:assert/strict";
import test from "node:test";
import { parseFragment } from "parse5";
import { checkLinkNames } from "./check-links.mjs";

test("fragment targets do not need a link name, but hyperlinks do", () => {
  const { childNodes } = parseFragment(
    '<a id="details"></a><a href="#details">Read the details</a>',
  );
  assert.doesNotThrow(() => checkLinkNames(childNodes, "page.html"));
  const unnamed = parseFragment('<a href="#details"></a>').childNodes;
  assert.throws(
    () => checkLinkNames(unnamed, "page.html"),
    /link has no accessible name/,
  );
});
