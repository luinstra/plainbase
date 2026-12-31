import { expect, it } from "vitest";
import { checkPreviewLinks, diagnosticsFromPreview } from "./editorDiagnostics";

it("maps UTF-8 link occurrence boundaries to body lines through BOM, frontmatter and mixed newlines", () => {
  const buffer = "\ufeff---\r\ntitle: X\r\n---\r\n😀 text\r\n[a](x)\r[b](y)\n";
  const a = new TextEncoder().encode(buffer.slice(0, buffer.indexOf("[a]"))).length;
  const b = new TextEncoder().encode(buffer.slice(0, buffer.indexOf("[b]"))).length;
  const html = `<p><a data-pb-link-error="not_found" data-pb-link-src="${a}-${a + 6}" data-pb-link-target="x">a</a>
    <a data-pb-link-error="not_found" data-pb-link-src="${b}-${b + 6}" data-pb-link-target="y">b</a></p>`;
  expect(diagnosticsFromPreview(buffer, html, buffer.indexOf("😀"))).toEqual([{ line: 2, message: "Broken link: x" }, { line: 3, message: "Broken link: y" }]);
});

it("counts a blank first body line below a closer that ends in a bare CR", () => {
  const buffer = "---\rtitle: X\r---\r\n[a](x)\n";
  const from = buffer.indexOf("[a]");
  const html = `<a data-pb-link-error="not_found" data-pb-link-src="${from}-${from + 6}" data-pb-link-target="x">a</a>`;
  expect(diagnosticsFromPreview(buffer, html, buffer.indexOf("\n"))).toEqual([{ line: 2, message: "Broken link: x" }]);
});

it("reports unmappable broken links without inventing a successful check", () => {
  expect(checkPreviewLinks("[a](x)", '<span data-pb-link-error="not_found" data-pb-link-target="x">a</span>', 0)).toEqual({ markers: [], unmapped: true });
});

it("rejects invalid boundaries and groups repeated occurrences on one line", () => {
  const buffer = "😀 [a](x) [b](y)";
  const broken = (range: string, target: string) => `<a data-pb-link-error="not_found" data-pb-link-src="${range}" data-pb-link-target="${target}"></a>`;
  expect(diagnosticsFromPreview(buffer, broken("5-11", "x") + broken("12-18", "y"), 0)).toEqual([{ line: 1, message: "Broken links: x, y" }]);
  for (const range of ["1-4", "0-2", "5-999", "11-5", "NaN-8", "0-0", "-1-4"]) {
    expect(diagnosticsFromPreview(buffer, broken(range, "wrong"), 0)).toEqual([]);
  }
});
