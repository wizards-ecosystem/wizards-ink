import assert from "node:assert/strict";
import test from "node:test";
import {
  documentationIdentity,
  sitePrelaunch,
  sitePublic,
} from "./site-metadata.mjs";

test("an indexable website preview can never declare a toolchain release", () => {
  const preview = { SITE_PUBLIC: "preview" };
  assert.ok(sitePrelaunch(preview) && sitePublic(preview));
  assert.equal(documentationIdentity(preview).released, false);
  assert.equal(sitePublic({ SITE_PUBLIC: "0" }), false);
  const releaseIdentity = {
    WIZZY_DOCS_VERSION: "0.3.0",
    WIZZY_LANGUAGE_LEVEL: "0.3",
    WIZZY_SOURCE_COMMIT: "a".repeat(40),
  };
  assert.throws(
    () => documentationIdentity({ ...preview, ...releaseIdentity }),
    /cannot declare a released version/,
  );
  assert.throws(
    () => documentationIdentity({ SITE_PUBLIC: "1" }),
    /requires WIZZY_DOCS_VERSION/,
  );
  assert.equal(
    documentationIdentity({ SITE_PUBLIC: "1", ...releaseIdentity }).released,
    true,
  );
});
