// @vitest-environment node
import { execFileSync } from "node:child_process";
import { existsSync, lstatSync, readdirSync, readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseSync, Visitor } from "vite";
import { describe, expect, it } from "vitest";

const ownFile = fileURLToPath(import.meta.url);
const frontendRoot = path.resolve(path.dirname(ownFile), "../..");
const repositoryRoot = path.resolve(frontendRoot, "..");

// Regular files only, unless `links`: then symlinks are listed too, not followed, so a linked directory is one entry.
function filesUnder(directory: string, links = false): string[] {
  if (!existsSync(directory)) return [];
  return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) return filesUnder(full, links);
    return entry.isFile() || (links && entry.isSymbolicLink()) ? [full] : [];
  });
}

// The only files outside contrib/ and docs/, Markdown files excepted, that may name contrib. Any other mention, in
// a build script, workflow, config or app source, fails until reviewed here, since such a file could carry contrib
// content into the binary. A symlink into contrib fails wherever it is, docs/ and Markdown included.
// An entry with `lines` allows only those exact trimmed lines, in order, so any new mention in that file fails too.
const contribReferenceAllowlist: Record<string, { reason: string; lines?: string[] }> = {
  ".gitattributes": { reason: "line-ending attributes git applies to contrib files; no build reads it" },
  "frontend/e2e/theme-selection.spec.ts": { reason: "Playwright spec reading a Tinted scheme as test input" },
  "frontend/src/__tests__/theme-boundary.test.ts": { reason: "this test" },
  "frontend/src/__tests__/theme-docs.test.ts": { reason: "checks that the contrib Tinted README cites the pinned corpus" },
  "frontend/src/__tests__/tinted/pipeline.ts": { reason: "the offline Tinted check, run by its own vitest config" },
  "server-rs/crates/plainbase-fs/src/local_theme_stylesheets.rs": {
    reason: "shipping source; its one mention is a fixture path inside #[cfg(test)]",
    lines: ['.join("../../../contrib/tinted/sources/upstream/base16-dracula.yaml"),'],
  },
};

// Known build inputs, checked even without git, since each one decides what enters the frontend bundle or binary.
const buildInputs = [
  "scripts/tasks/cargo.py", "server-rs/crates/plainbase-http/build.rs", "server-rs/crates/plainbase-http/frontend_table.rs",
  ".github/workflows/release.yml", "scripts/ci/stage-docker-binary.sh", "Dockerfile", "frontend/vite.config.ts",
  "frontend/plugins/themeStylesheets.ts", "mise.toml", "frontend/package.json",
];

// Vite copies a symlink's target into the dist and include_bytes! reads through one, so a link counts by where it
// resolves. A dangling link carries nothing.
function resolvesIntoContrib(full: string): boolean {
  if (!lstatSync(full, { throwIfNoEntry: false })?.isSymbolicLink() || !existsSync(full)) return false;
  const relative = path.relative(realpathSync(path.join(repositoryRoot, "contrib")), realpathSync(full));
  return relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
}

// The walk needs git; a source archive has none, which scripts/tasks/checkout_guard.py also tolerates.
function isGitCheckout(): boolean {
  try {
    const top = execFileSync("git", ["-C", repositoryRoot, "rev-parse", "--show-toplevel"], { encoding: "utf8", stdio: ["ignore", "pipe", "ignore"] });
    return realpathSync(top.trim()) === realpathSync(repositoryRoot);
  } catch {
    return false;
  }
}

// Tracked and new unignored text files, so ignored build output, node_modules and target never count.
function contribReferences(): string[] {
  const listed = execFileSync("git", ["-C", repositoryRoot, "ls-files", "-z", "--cached", "--others", "--exclude-standard"], { encoding: "utf8" });
  return [...new Set(listed.split("\0"))].filter((file) => {
    if (file === "" || file.startsWith("contrib/")) return false;
    const full = path.join(repositoryRoot, file);
    if (resolvesIntoContrib(full)) return true;
    if (file.startsWith("docs/") || file.endsWith(".md")) return false;
    if (!lstatSync(full, { throwIfNoEntry: false })?.isFile()) return false;
    const bytes = readFileSync(full);
    return !bytes.includes(0) && /\bcontrib\b/.test(bytes.toString("utf8"));
  }).sort();
}

function cssImports(directory: string): string[] {
  return readdirSync(directory, { withFileTypes: true })
    .filter((entry) => entry.isFile() && entry.name.endsWith(".css"))
    .flatMap((entry) => {
      const source = readFileSync(path.join(directory, entry.name), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
      return [...source.matchAll(/@import\s+([^;]+);/g)].map((match) => {
        const target = match[1].match(/^(?:url\(\s*)?["']([^"']+)["']/);
        return target ? target[1] : match[1].trim();
      });
    });
}

function quotedEnd(source: string, start: number): number {
  const quote = source[start];
  if (quote === "`") return templateEnd(source, start);
  for (let index = start + 1; index < source.length; index++) {
    if (source[index] === "\\") index++;
    else if (source[index] === quote) return index + 1;
  }
  return source.length;
}

function interpolationEnd(source: string, start: number): number {
  let depth = 1;
  for (let index = start; index < source.length; index++) {
    const character = source[index];
    if (character === '"' || character === "'" || character === "`") {
      index = quotedEnd(source, index) - 1;
      continue;
    }
    const end = commentEnd(source, index);
    if (end !== undefined) {
      index = end - 1;
      continue;
    }
    if (character === "{") depth++;
    else if (character === "}" && --depth === 0) return index;
  }
  return source.length;
}

function templateEnd(source: string, start: number, onExpression?: (expression: string) => void): number {
  for (let index = start + 1; index < source.length; index++) {
    if (source[index] === "\\") index++;
    else if (source[index] === "`") return index + 1;
    else if (source.startsWith("${", index)) {
      const expressionStart = index + 2;
      const end = interpolationEnd(source, expressionStart);
      onExpression?.(source.slice(expressionStart, end));
      index = end;
    }
  }
  return source.length;
}

function commentEnd(source: string, start: number): number | undefined {
  if (source.startsWith("//", start)) {
    const end = source.indexOf("\n", start + 2);
    return end < 0 ? source.length : end;
  }
  if (source.startsWith("/*", start)) {
    const end = source.indexOf("*/", start + 2);
    return end < 0 ? source.length : end + 2;
  }
  return undefined;
}

function firstArgument(source: string, start: number): string {
  let depth = 0;
  for (let index = start; index < source.length; index++) {
    const character = source[index];
    if (character === '"' || character === "'" || character === "`") {
      index = quotedEnd(source, index) - 1;
      continue;
    }
    const end = commentEnd(source, index);
    if (end !== undefined) {
      index = end - 1;
      continue;
    }
    if (character === "(" || character === "[" || character === "{") depth++;
    else if (character === ")" || character === "]" || character === "}") {
      if (depth === 0) return source.slice(start, index).trim();
      depth--;
    } else if (character === "," && depth === 0) return source.slice(start, index).trim();
  }
  return source.slice(start).trim();
}

function importSpecifiers(source: string, filename = "module.tsx"): string[] {
  const parsed = parseSync(filename, source, { preserveParens: false });
  if (parsed.errors.length > 0) throw new Error(`Cannot scan module imports in ${filename}: ${parsed.errors[0].message}`);
  const specifiers: string[] = [];
  new Visitor({
    ImportDeclaration(node) { specifiers.push(node.source.value); },
    ExportAllDeclaration(node) { specifiers.push(node.source.value); },
    ExportNamedDeclaration(node) {
      if (node.source) specifiers.push(node.source.value);
    },
    ImportExpression(node) {
      const target = node.source;
      if (target.type === "Literal" && typeof target.value === "string") specifiers.push(target.value);
      else if (target.type === "TemplateLiteral" && target.expressions.length === 0) {
        const value = target.quasis[0].value.cooked;
        if (value !== null) specifiers.push(value);
      }
    },
  }).visit(parsed.program);
  return specifiers;
}

function writeArguments(source: string): string[] {
  const argumentsFound: string[] = [];
  for (let index = 0; index < source.length; index++) {
    const character = source[index];
    if (character === "`") {
      index = templateEnd(source, index, (expression) => argumentsFound.push(...writeArguments(expression))) - 1;
      continue;
    }
    if (character === '"' || character === "'") {
      index = quotedEnd(source, index) - 1;
      continue;
    }
    const end = commentEnd(source, index);
    if (end !== undefined) {
      index = end - 1;
      continue;
    }
    if (character !== "w" || (index > 0 && /[\w$]/.test(source[index - 1]))) continue;
    const call = source.slice(index).match(/^writeFile(?:Sync)?\s*\(/);
    if (call) argumentsFound.push(firstArgument(source, index + call[0].length));
  }
  return argumentsFound;
}

function targetsFrozenFixtures(argument: string): boolean {
  if (/(?:^|[\\/"'\x60])contrib[\\/]/.test(argument) || /["'\x60]contrib["'\x60]/.test(argument)) return true;
  const segmentPairs = ["e2e", "__tests__"];
  return segmentPairs.some((segment) => {
    const directPath = new RegExp(`\\b${segment}[\\\\/]+fixtures\\b`);
    const joinedPath = new RegExp(`["'\x60]${segment}["'\x60]\\s*,\\s*["'\x60]fixtures["'\x60]`);
    return directPath.test(argument) || joinedPath.test(argument);
  });
}

describe("theme source boundaries", () => {
  it("theme source and fixtures are not app imports", () => {
    const applicationFiles = filesUnder(path.join(frontendRoot, "src"))
      .filter((file) => /\.(ts|tsx|html)$/.test(file))
      .filter((file) => !/\.test\.tsx?$/.test(file))
      .filter((file) => !path.relative(frontendRoot, file).split(path.sep).includes("__tests__"));
    expect.soft(applicationFiles).toContain(path.join(frontendRoot, "src", "lib", "mermaid.ts"));
    expect.soft(applicationFiles).not.toContain(path.join(frontendRoot, "src", "lib", "mermaid.test.ts"));
    const indexFile = path.join(frontendRoot, "index.html");
    const forbidden = ["styles/themes/", "__tests__/fixtures", "e2e/", "contrib/", "__tests__/tinted"];
    const imported = [...applicationFiles, indexFile].flatMap((file) => {
      const source = readFileSync(file, "utf8");
      const fragments = forbidden.filter((fragment) => source.includes(fragment));
      if (/\b(?:from\s*|import\s*(?:\(\s*)?)["']yaml["']/.test(source)) fragments.push("yaml-import");
      return fragments.map((fragment) => ({
        file: path.relative(frontendRoot, file),
        fragment,
      }));
    });
    expect(imported).toEqual([]);
    expect.soft([...new Set(cssImports(path.join(frontendRoot, "src", "styles")))].sort()).toEqual([
      "./fonts.css",
      "tailwindcss",
    ]);
    expect.soft(existsSync(path.join(frontendRoot, "src", "styles", "tokens.css"))).toBe(false);
    expect(cssImports(path.join(frontendRoot, "src", "styles", "themes"))).toEqual([]);
    const html = readFileSync(indexFile, "utf8");
    const stylesheetLinks = [...html.matchAll(/<link\b[^>]*>/gi)]
      .filter(([tag]) => {
        const relation = tag.match(/\brel\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/i);
        return relation && (relation[1] ?? relation[2] ?? relation[3]).toLowerCase().split(/\s+/).includes("stylesheet");
      });
    expect(stylesheetLinks).toHaveLength(1);
    const [appLink] = stylesheetLinks;
    expect(appLink[0]).toMatch(/\bhref\s*=\s*["']\/src\/styles\/app\.css["']/);
    expect(appLink[0]).not.toMatch(/\s(?:media|disabled)(?:\s|=|\/?>)/i);
    const bootstrap = html.match(/<script\b(?![^>]*\bsrc\s*=)[^>]*>[\s\S]*?<\/script>/i);
    expect(bootstrap).not.toBeNull();
    expect(appLink.index).toBeGreaterThanOrEqual(bootstrap!.index! + bootstrap![0].length);
    expect(appLink.index! + appLink[0].length).toBeLessThanOrEqual(html.indexOf("</head>"));
  });

  it("application modules import no stylesheets", () => {
    const offending = filesUnder(path.join(frontendRoot, "src"))
      .filter((file) => /\.(ts|tsx)$/.test(file))
      .filter((file) => !path.relative(frontendRoot, file).split(path.sep).includes("__tests__"))
      .filter((file) => importSpecifiers(readFileSync(file, "utf8"), file).some((specifier) => /\.css(?:\?|$)/.test(specifier)))
      .map((file) => path.relative(frontendRoot, file));
    expect(offending, `stylesheet imports in application modules: ${offending.join(", ")}`).toEqual([]);
  });

  it("tripwire: the import scan recognizes stylesheet specifiers and skips comments and strings", () => {
    const imports = [
      ['import sheet from "./a.css";', "./a.css"],
      ['export { sheet } from "./a.css";', "./a.css"],
      ['export * from "./a.css";', "./a.css"],
      ['export * as sheet from "./a.css";', "./a.css"],
      ['export type { Sheet } from "./a.css";', "./a.css"],
      ['import "./a.css";', "./a.css"],
      ['import("./a.css");', "./a.css"],
      ['import("./a.css?inline");', "./a.css?inline"],
      ['import { sheet } /* note */ from "./a.css";', "./a.css"],
      ['import(/* note */ "./a.css", { with: { type: "css" } });', "./a.css"],
      ['import(`./a.css`);', "./a.css"],
      ['`${import("./a.css")}`', "./a.css"],
    ];
    for (const [source, specifier] of imports) {
      expect(importSpecifiers(source), source).toEqual([specifier]);
      expect(importSpecifiers(source).filter((value) => /\.css(?:\?|$)/.test(value)), source).toEqual([specifier]);
    }
    for (const source of [
      '// import "./a.css";',
      '// export * from "./a.css";',
      '/* import("./a.css"); */',
      'const example = \'import "./a.css";\';',
      'const example = `import "./a.css";`;',
      'loader.import("./a.css");',
      'import("./a.css" + suffix);',
      'import(`./${name}.css`);',
    ]) expect(importSpecifiers(source), source).toEqual([]);
  });

  it("tripwire: a quote in a regular expression does not hide a later stylesheet import", () => {
    expect(importSpecifiers(`const pattern = /'/; import("./a.css");`)).toEqual(["./a.css"]);
    expect(importSpecifiers(`const pattern = /["']/; import("./a.css");`)).toEqual(["./a.css"]);
    expect(importSpecifiers(`const ratio = total / (await import("./a.css")).value / count;`)).toEqual(["./a.css"]);
  });

  it("theme source and fixtures are not public assets", () => {
    const assets = filesUnder(path.join(frontendRoot, "public"))
      .filter((file) => /\.(css|json)$/i.test(file))
      .map((file) => path.relative(frontendRoot, file));
    expect(assets).toEqual([]);
  });

  it("tripwire: no test writes into the frozen fixture directories", () => {
    for (const directory of ["e2e", "__tests__"]) {
      const argument = `path.join("${directory}", "fixtures", "x.json")`;
      const interpolatedCall = 'console.info(`${writeFileSync(' + argument + ', "")}`)';
      expect(writeArguments(interpolatedCall).filter(targetsFrozenFixtures)).toEqual([argument]);
    }
    const contribArgument = 'path.join("contrib", "tinted", "x")';
    expect(writeArguments('writeFileSync(' + contribArgument + ', "")').filter(targetsFrozenFixtures)).toEqual([contribArgument]);
    const testFiles = [
      ...filesUnder(path.join(frontendRoot, "src", "__tests__")),
      ...filesUnder(path.join(frontendRoot, "e2e")),
    ].filter((file) => file !== ownFile);
    const fixtureWrites = testFiles.flatMap((file) => writeArguments(readFileSync(file, "utf8"))
      .filter(targetsFrozenFixtures)
      .map((argument) => ({ file: path.relative(frontendRoot, file), argument })));
    // This string heuristic catches literal paths and joined segments. Dynamic paths can evade it.
    expect(fixtureWrites).toEqual([]);
  });

  it("the contract ships with its documentation", () => {
    const tintedRoot = path.join(repositoryRoot, "contrib", "tinted");
    expect.soft(existsSync(path.join(repositoryRoot, "docs", "theming.md")), "theming guide exists").toBe(true);
    const releaseNotes = readFileSync(path.join(repositoryRoot, "docs", "release-notes", "0.6.0.md"), "utf8");
    expect.soft(releaseNotes, "release notes name theme inputs").toContain("--pb-theme-");
    expect.soft(releaseNotes, "release notes link the guide").toContain("](https://github.com/luinstra/plainbase/blob/v0.6.0/docs/theming.md)");
    const readme = readFileSync(path.join(tintedRoot, "README.md"), "utf8").toLowerCase();
    expect.soft(readme, "Tinted README is released").not.toContain("unreleased");
    expect.soft(readme, "Tinted README names the contract").not.toContain("candidate");
    for (const file of readdirSync(path.join(tintedRoot, "generated")).sort()) {
      const output = readFileSync(path.join(tintedRoot, "generated", file), "utf8");
      const outputHeader = output.match(/^\s*\/\*([\s\S]*?)\*\//)?.[1] ?? "";
      expect.soft(outputHeader.toLowerCase(), `generated header ${file}`).not.toContain("unreleased");
    }
    const template = readFileSync(path.join(tintedRoot, "templates", "default.mustache"), "utf8");
    const templateHeader = template.match(/^\s*\/\*([\s\S]*?)\*\//)?.[1] ?? "";
    expect.soft(templateHeader.toLowerCase(), "Tinted template header").not.toContain("unreleased");
    for (const file of ["generic.css", "light.css", "dark.css"]) {
      const css = readFileSync(path.join(frontendRoot, "src", "styles", "themes", file), "utf8");
      const cssHeader = css.match(/^\s*\/\*([\s\S]*?)\*\//)?.[1] ?? "";
      expect.soft(cssHeader.toLowerCase(), `theme header ${file}`).not.toContain("unreleased");
    }
    const roster = JSON.parse(readFileSync(path.join(frontendRoot, "src", "__tests__", "fixtures", "theme", "roster.json"), "utf8")) as { description: string };
    expect.soft(roster.description.toLowerCase(), "roster description").not.toContain("unreleased");
    const frozen = JSON.parse(readFileSync(path.join(frontendRoot, "src", "__tests__", "fixtures", "theme", "generic-frozen.json"), "utf8")) as { notes: string[] };
    expect.soft(frozen.notes.join("\n").toLowerCase(), "generic frozen notes").not.toContain("unreleased");
    const helper = readFileSync(path.join(frontendRoot, "src", "__tests__", "themeCandidates.ts"), "utf8");
    const notes = helper.match(/notes:\s*\[([^\]]*)\]/)?.[1] ?? "unreleased";
    expect.soft(notes.toLowerCase(), "theme helper notes").not.toContain("unreleased");
    const generic = readFileSync(path.join(frontendRoot, "src", "styles", "themes", "generic.css"), "utf8");
    const header = generic.match(/^\s*\/\*([\s\S]*?)\*\//)?.[1] ?? "";
    for (const marker of ["--pb-theme-", "localStorage"]) expect.soft(header, `generic marker ${marker}`).toContain(marker);
    expect.soft(header, "generic display-mode marker").toMatch(/(?<![\w-])pb-theme(?![\w-])/);
  });

  it("contrib tooling is neither an app input nor an embedded resource", (context) => {
    const generated = readdirSync(path.join(repositoryRoot, "contrib", "tinted", "generated")).sort();
    const exposed = filesUnder(path.join(frontendRoot, "public"), true)
      .filter((file) => resolvesIntoContrib(file) || /\.(yaml|yml|mustache)$/i.test(file) || generated.includes(path.basename(file)))
      .map((file) => path.relative(frontendRoot, file)).sort();
    expect(exposed).toEqual([]);
    for (const [file, { lines }] of Object.entries(contribReferenceAllowlist)) {
      if (!lines) continue;
      const mentions = readFileSync(path.join(repositoryRoot, file), "utf8").split(/\r?\n/)
        .map((line) => line.trim()).filter((line) => /\bcontrib\b/.test(line));
      expect(mentions, `${file}: lines naming contrib`).toEqual(lines);
    }
    for (const file of buildInputs) expect(readFileSync(path.join(repositoryRoot, file), "utf8"), file).not.toMatch(/\bcontrib\b/);
    const checkout = isGitCheckout();
    if (process.env.CI && !checkout) {
      throw new Error("CI must run from a git checkout of this repository, or the walk for files naming contrib cannot run");
    }
    // Hard checks only above this line: the skip ends the test.
    context.skip(!checkout, "not a git checkout (for example a source archive), so the walk for files naming contrib cannot run");
    expect(contribReferences()).toEqual(Object.keys(contribReferenceAllowlist).sort());
  });
});
