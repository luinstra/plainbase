// @vitest-environment node
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { declarations, rows, stripComments, topLevelBlocks } from "./contrastResolver";
import { assemble, genericCss, PUBLIC, roster, rowName, rowRatio, type Mode } from "./themeCandidates";

// The server embeds these sheets; a unit test beside them ties this directory to its table.
const directory = "../server/crates/plainbase-domain/src/theming/shipped";
const files = existsSync(directory) ? readdirSync(directory).sort() : [];
const names = files.flatMap((file) => /^(.+)-light\.css$/.exec(file)?.slice(1) ?? []);
const modes: Mode[] = ["light", "dark"];
// Past the required four, the generic layer defaults each of these to the foreground (or the muted foreground),
// so a pair without them tints added and removed diff lines alike and renders code in one colour.
const declaredInputs = [
  ...Object.keys(roster.inputs).filter((input) => roster.inputs[input].required),
  ...["destructive", "warning", "success", "syntax-keyword", "syntax-string", "syntax-comment", "syntax-literal", "syntax-title",
    "syntax-attribute"].map((input) => `--pb-theme-${input}`),
];
const sheet = (name: string, mode: Mode) => readFileSync(`${directory}/${name}-${mode}.css`, "utf8");
const inputs = (name: string, mode: Mode) => declarations(stripComments(sheet(name, mode)));

describe("shipped theme pairs", () => {
  it("ship at least one pair, each light sheet with its dark", () => {
    expect(names, directory).not.toEqual([]);
    expect(files).toEqual(names.flatMap((name) => [`${name}-dark.css`, `${name}-light.css`]).sort());
  });
});

for (const name of names) {
  describe(name, () => {
    it.each(modes)("%s declares only public inputs, as six-digit hex", (mode) => {
      // Every declaration, not only custom properties: a plain property such as color-scheme is not an input.
      for (const { body } of topLevelBlocks(sheet(name, mode))) {
        for (const declaration of body.split(";").map((part) => part.trim()).filter(Boolean)) {
          const [input, value] = declaration.split(/\s*:\s*/);
          expect.soft(PUBLIC, `${mode} ${declaration}`).toContain(input);
          expect.soft(value, `${mode} ${declaration}`).toMatch(/^#[\da-f]{6}$/i);
        }
      }
    });
    it.each(modes)("%s declares the required inputs and its own feedback and syntax colours", (mode) => {
      expect(Object.keys(inputs(name, mode))).toEqual(expect.arrayContaining(declaredInputs));
    });
    it.each(modes)("%s meets every contrast floor over the generic layer", (mode) => {
      const map = assemble(mode, [genericCss(), sheet(name, "light"), sheet(name, "dark")]);
      for (const row of rows) {
        expect.soft(rowRatio(map, row), `${mode} ${rowName(row)}`).toBeGreaterThanOrEqual(row[2]);
      }
    });
  });
}
