# /// script
# requires-python = ">=3.11"
# dependencies = ["tomli-w==1.2.0"]
# ///

"""Convert an offline Plainbase installation's HOCON files to TOML."""

# File keys and shapes follow plainbase-config's config_loader and config_input_catalog.

import argparse
import ctypes
import errno
import json
import os
import re
import stat
import sys
from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import Path
from tempfile import NamedTemporaryFile
from typing import Any

import tomli_w

FILES = (("plainbase.conf", "plainbase.toml"), ("roots.conf", "roots.toml"))
STRICT_TEXT = object()
OPERATOR = {
    "contentDir": str,
    "host": str,
    "port": int,
    "maxWriteBodyBytes": int,
    "maxAssetBytes": int,
    "git": {"enabled": bool, "authorName": str, "authorEmail": str},
    "auth": {
        "mode": str,
        "trustedProxy": list,
        "insecureHttp": bool,
        "proxySecret": str,
        "proxyIdentityHeader": str,
        "mcpAllowedHosts": list,
        "mcpAllowedOrigins": list,
        "agentDirectCommit": {"globs": list, "roots": {"*": list}},
    },
    "storage": {
        "backend": str,
        "object": {
            "endpoint": str,
            "bucket": str,
            "region": str,
            "prefix": str,
            "pathStyle": bool,
            "pollSeconds": int,
        },
    },
    "theme": {"light": STRICT_TEXT, "dark": STRICT_TEXT},
}
ROOT = {
    "backend": str,
    "path": str,
    "editable": bool,
    "history": str,
    "discussionsEnabled": bool,
    "displayName": str,
    "includes": list,
    "excludes": list,
    "folderLabels": {"*": STRICT_TEXT},
}

# HOCON punctuation and comments delimit bare text, including without spaces.
# Capture numeric spelling here and interpret it only for numeric TOML fields.
NUMBER = r"-?[0-9]+(?:\.[0-9]*)?(?:[eE][+-]?[0-9]+)?"
INTEGER = re.compile(r"[+-]?[0-9]+")
DECIMAL = re.compile(r"[+-]?(?:[0-9]+(?:\.[0-9]*)?|\.[0-9]+)(?:[eE][+-]?[0-9]+)?")
BARE_KEY = re.compile(r"[A-Za-z0-9_/-]+(?:\.[A-Za-z0-9_/-]+)*")
SYNTAX = re.compile(
    r'(?P<triple>""".*?"*""")|(?P<quoted>"(?:[^"\\\n]|\\[^\n])*")'
    r'|(?P<broken_quote>"[^\n]*)'
    r"|(?P<comment>(?://|\#)[^\n]*)|(?P<space>[ \t\r\ufeff]+)|(?P<newline>\n)"
    r"|(?P<reference>\$\{(?P<name>[^}\n]*)\})"
    r"|(?P<symbol>\+=|[{}\[\],:=])"
    rf"|(?P<number>{NUMBER})(?![^\s\ufeff\"$#{{}}\[\],:=/])"
    r"""|(?P<bare>(?:/(?!/)|[^/\s\ufeff$"{}\[\]:=,+#`^?!@*&\\\x00-\x1f])+)"""
    r"|(?P<unsupported>.)",
    re.DOTALL,
)
SEPARATORS = {"\n", ","}
END_VALUE = SEPARATORS | {"}", "]", ""}
INVALID = object()


class ConversionError(Exception):
    def __init__(self, message: str, line: int | None = None) -> None:
        super().__init__(message)
        self.line = line


@dataclass(frozen=True)
class Token:
    kind: str
    text: str
    line: int
    start: int
    end: int


@dataclass(frozen=True)
class Scalar:
    spelling: str
    is_text: bool


@dataclass(frozen=True)
class Reference:
    parts: tuple[str, ...]
    optional: bool


@dataclass(frozen=True, eq=False)
class Value:
    data: Any
    line: int
    ignores_fallback: bool = False


@dataclass(frozen=True)
class Concat:
    parts: tuple[Value, ...]
    gaps: tuple[str, ...]


@dataclass(frozen=True)
class Fallback:
    newer: Value
    older: Value


@dataclass(frozen=True)
class Append:
    element: Value
    previous: Value | None = None


def merge(newer: Value, older: Value | None) -> Value:
    if older is None or newer.ignores_fallback:
        return newer
    if isinstance(newer.data, Append):
        append = newer.data
        previous = older if append.previous is None else merge(append.previous, older)
        return Value(Append(append.element, previous), newer.line)
    if (
        isinstance(newer.data, dict)
        and isinstance(older.data, Fallback)
        and isinstance(older.data.newer.data, dict)
    ):
        # Consecutive known objects merge before an unresolved older value can
        # contribute fields or an origin.
        return merge(merge(newer, older.data.newer), older.data.older)
    if isinstance(newer.data, (Reference, Concat, Fallback)) or (
        isinstance(newer.data, dict)
        and isinstance(older.data, (Reference, Concat, Fallback, Append))
    ):
        return Value(Fallback(newer, older), newer.line)
    if not isinstance(newer.data, dict):
        return newer
    if not isinstance(older.data, dict):
        return Value(newer.data, newer.line, ignores_fallback=True)

    fields = dict(newer.data)
    changed = False
    for key, old_child in older.data.items():
        new_child = fields.get(key)
        child = old_child if new_child is None else merge(new_child, old_child)
        fields[key] = child
        changed |= child is not new_child
    # Typesafe merges the object origins only if the older object contributes
    # to this merge. A dotted override can keep an earlier merged origin.
    line = min(newer.line, older.line) if changed else newer.line
    if not changed and not older.ignores_fallback:
        return newer
    return Value(fields, line, older.ignores_fallback)


def fallback_layers(value: Value) -> Iterator[Value]:
    if isinstance(value.data, Fallback):
        yield from fallback_layers(value.data.newer)
        yield from fallback_layers(value.data.older)
    else:
        yield value


def append_lines(value: Value) -> Iterator[int]:
    data = value.data
    if isinstance(data, Append):
        yield value.line
        if data.previous is not None:
            yield from append_lines(data.previous)
        yield from append_lines(data.element)
    elif isinstance(data, Fallback):
        yield from append_lines(data.newer)
        yield from append_lines(data.older)
    elif isinstance(data, dict):
        for child in data.values():
            yield from append_lines(child)
    elif isinstance(data, (list, Concat)):
        for child in data.parts if isinstance(data, Concat) else data:
            yield from append_lines(child)


class Hocon:
    def __init__(self, path: Path, source: str) -> None:
        self.path = path
        self.source = source
        self.problems: list[tuple[int, str]] = []
        self.references: dict[int, Value] = {}
        self.tokens: list[Token] = []
        self.cursor = 0
        line = 1
        for match in SYNTAX.finditer(source):
            kind = match.lastgroup
            assert kind is not None
            if kind not in {"space", "comment"}:
                token = Token(kind, match[0], line, match.start(), match.end())
                self.tokens.append(token)
                if kind == "reference":
                    self.references[token.start] = self.reference(token)
            line += match[0].count("\n")
        self.tokens.append(Token("end", "", line, len(source), len(source)))

    @property
    def token(self) -> Token:
        return self.tokens[self.cursor]

    def take(self) -> Token:
        token = self.token
        self.cursor += 1
        return token

    def newlines(self) -> None:
        while self.token.kind == "newline":
            self.take()

    def problem(self, line: int, reason: str) -> Value:
        self.problems.append((line, reason))
        return Value(INVALID, line)

    def problems_text(self) -> str:
        return "\n".join(
            f"{self.path}:{line}: {reason}"
            for line, reason in sorted(set(self.problems))
        )

    def quoted(self, token: Token) -> str:
        if token.kind == "triple":
            return token.text[3:-3]
        try:
            decoded = json.loads(token.text)
            decoded.encode("utf-8")
            return decoded
        except json.JSONDecodeError as error:
            raise ConversionError(f"{error.msg} in quoted HOCON string") from None
        except UnicodeEncodeError:
            raise ConversionError("unpaired surrogate in quoted HOCON string") from None

    def key(self) -> tuple[str, ...]:
        token = self.take()
        if token.kind == "quoted":
            key = self.quoted(token)
            if re.search(r"\\(?!u[0-9a-fA-F]{4})", token.text):
                raise ConversionError(
                    "escaped quoted HOCON key requires manual conversion"
                )
            if not self.token.text.startswith("."):
                return (key,)
        if (
            token.kind in {"bare", "number"}
            and BARE_KEY.fullmatch(token.text)
            and not self.token.text.startswith(".")
        ):
            return tuple(token.text.split("."))
        if token.kind == "quoted" or (
            token.text.endswith(".") and self.token.kind == "quoted"
        ):
            raise ConversionError(
                "quoted components in dotted HOCON keys are unsupported; "
                "use an object block with a quoted key"
            )
        raise ConversionError(
            "invalid HOCON: expected a key/value assignment or object"
        )

    def object(self, closing: str, line: int) -> Value:
        fields: dict[str, Value] = {}
        self.newlines()
        while self.token.text not in {closing, ""}:
            start = self.token
            try:
                if start.kind == "bare" and start.text == "include":
                    raise ConversionError("HOCON include requires manual conversion")
                parts = self.key()
                operator = self.token.text
                if operator in {"=", ":", "+="}:
                    self.take()
                    self.newlines()
                elif operator != "{":
                    raise ConversionError(
                        "invalid HOCON: expected a key/value assignment or object",
                        self.token.line,
                    )
                value = self.value(closing)
                if operator == "+=":
                    value = Value(Append(value), start.line)
                for part in reversed(parts[1:]):
                    value = Value({part: value}, value.line)
                fields[parts[0]] = merge(value, fields.get(parts[0]))
                if self.token.text not in {closing, "", "\n", ","}:
                    raise ConversionError(self.expected_end(closing), self.token.line)
            except ConversionError as error:
                self.problem(error.line or start.line, str(error))
                while self.token.text not in {closing, "", "\n", ","}:
                    self.take()
            if self.token.text == ",":
                self.take()
            self.newlines()
        if closing:
            if self.token.text == closing:
                self.take()
            else:
                self.problem(line, self.expected_end(closing))
        return Value(fields, line)

    @staticmethod
    def expected_end(closing: str) -> str:
        return (
            f"invalid HOCON: Expected {closing!r}"
            if closing
            else "invalid HOCON: Expected end of text"
        )

    def array(self, line: int) -> Value:
        items = []
        self.newlines()
        while self.token.text != "]":
            items.append(self.value("]"))
            if self.token.text not in {"\n", ",", "]"}:
                raise ConversionError(self.expected_end("]"), self.token.line)
            if self.token.text == ",":
                self.take()
            self.newlines()
        self.take()
        return Value(items, line)

    def reference(self, token: Token) -> Value:
        name = token.text[2:-1].strip(" \t\r")
        optional = name.startswith("?")
        if optional:
            name = name[1:]
        if not BARE_KEY.fullmatch(name):
            # A quoted path can contain dots that are part of a key.
            return self.problem(
                token.line,
                "optional environment substitution is unsupported"
                if optional
                else "substitution has no resolvable same-file value for this path",
            )
        return Value(Reference(tuple(name.split(".")), optional), token.line)

    def value(self, closing: str) -> Value:
        parts = []
        gaps = []
        end = self.token.start
        while self.token.text not in END_VALUE:
            token = self.take()
            gaps.append(self.source[end : token.start])
            match token.kind, token.text:
                case "symbol", "{":
                    part = self.object("}", token.line)
                case "symbol", "[":
                    part = self.array(token.line)
                case "quoted" | "triple", _:
                    try:
                        part = Value(Scalar(self.quoted(token), True), token.line)
                    except ConversionError as error:
                        part = self.problem(token.line, str(error))
                case "number", _:
                    part = Value(Scalar(token.text, False), token.line)
                case "bare", "null":
                    part = Value(None, token.line)
                case "bare", _:
                    part = Value(
                        Scalar(token.text, token.text not in {"true", "false"}),
                        token.line,
                    )
                case "reference", _:
                    part = self.references[token.start]
                case "broken_quote", _:
                    raise ConversionError(self.expected_end(closing), token.line)
                case _:
                    raise ConversionError(
                        "invalid HOCON: unsupported token in value", token.line
                    )
            parts.append(part)
            end = self.tokens[self.cursor - 1].end
        if not parts:
            raise ConversionError("invalid HOCON: expected a value", self.token.line)
        if len(parts) == 1:
            return parts[0]
        if all(isinstance(part.data, dict) for part in parts):
            return self.concatenate(parts[0].line, parts, ())
        return Value(Concat(tuple(parts), tuple(gaps[1:])), parts[0].line)

    def parse(self) -> Value:
        self.newlines()
        start = self.token
        if start.text == "{":
            self.take()
            root = self.object("}", start.line)
            self.newlines()
            if self.token.text:
                self.problem(self.token.line, self.expected_end(""))
        else:
            root = self.object("", start.line)

        cache: dict[Value, Value] = {}

        def refuse_ambiguous_appends(value: Value) -> bool:
            lines = set(append_lines(value))
            for line in lines:
                self.problem(
                    line,
                    "cannot determine the previous += value across an object replacement",
                )
            return bool(lines)

        def get(target: Reference, seen: frozenset[Value]) -> Value | None:
            value = root
            for name in target.parts:
                if not isinstance(value.data, dict):
                    value = resolve(value, seen)
                if not isinstance(value.data, dict) or name not in value.data:
                    return None
                value = value.data[name]
            return value if isinstance(value.data, (dict, list)) else resolve(value, seen)

        def resolve(value: Value, seen: frozenset[Value]) -> Value:
            if value in cache:
                return cache[value]
            if value in seen:
                return self.problem(
                    value.line, "cyclic or self-referential substitution"
                )
            seen = seen | {value}
            data = value.data
            if isinstance(data, Reference):
                target = get(data, seen)
                if target is None:
                    name = ".".join(data.parts)
                    if data.optional:
                        reason = f"optional environment substitution is unsupported: ${{?{name}}}"
                    else:
                        suffix = (
                            f" ${{{name}}}"
                            if re.fullmatch(r"[A-Z_][A-Z0-9_]*", name)
                            else ""
                        )
                        reason = f"substitution{suffix} has no resolvable same-file value (environment unsupported)"
                    result = self.problem(value.line, reason)
                elif isinstance(target.data, (dict, list)):
                    result = self.problem(
                        value.line,
                        "object and list substitutions are not converted. Please inline the values in the HOCON file.",
                    )
                else:
                    result = target
            elif isinstance(data, dict):
                if value.ignores_fallback and refuse_ambiguous_appends(value):
                    result = Value(INVALID, value.line)
                else:
                    result = Value(
                        {name: resolve(child, seen) for name, child in data.items()},
                        value.line,
                        value.ignores_fallback,
                    )
            elif isinstance(data, list):
                result = Value([resolve(child, seen) for child in data], value.line)
            elif isinstance(data, Append):
                previous = (
                    resolve(data.previous, seen).data
                    if data.previous is not None
                    else []
                )
                if previous is INVALID:
                    result = Value(INVALID, value.line)
                elif isinstance(previous, list):
                    result = Value([*previous, resolve(data.element, seen)], value.line)
                else:
                    result = self.problem(
                        value.line, "incompatible HOCON value types in +="
                    )
            elif isinstance(data, Fallback):
                if refuse_ambiguous_appends(value):
                    result = Value(INVALID, value.line)
                else:
                    layers = fallback_layers(value)
                    result = resolve(next(layers), seen)
                    for layer in layers:
                        if not isinstance(result.data, dict) or result.ignores_fallback:
                            break
                        result = merge(result, resolve(layer, seen))
            elif isinstance(data, Concat):
                parts = [
                    part if isinstance(part.data, dict) else resolve(part, seen)
                    for part in data.parts
                ]
                result = self.concatenate(value.line, parts, data.gaps)
                if isinstance(result.data, dict):
                    result = resolve(result, seen)
            else:
                result = value
            cache[value] = result
            return result

        result = resolve(root, frozenset())
        for reference in self.references.values():
            resolve(reference, frozenset())
        return result

    def concatenate(
        self, line: int, parts: list[Value], gaps: tuple[str, ...]
    ) -> Value:
        if any(part.data is INVALID for part in parts):
            return Value(INVALID, line)
        if all(isinstance(part.data, dict) for part in parts):
            result = parts[0]
            for part in parts[1:]:
                result = merge(part, result)
            return result
        if all(isinstance(part.data, list) for part in parts):
            return Value([item for part in parts for item in part.data], line)
        if all(isinstance(part.data, Scalar) or part.data is None for part in parts):
            spelling = "".join(
                gap + ("null" if part.data is None else part.data.spelling)
                for gap, part in zip(("", *gaps), parts, strict=True)
            )
            return Value(Scalar(spelling, True), line)
        return self.problem(line, "incompatible HOCON value types")


def numbered_items(value: dict[str, Value], key: str) -> list[Value]:
    indexed = {}
    for name, item in value.items():
        if not re.fullmatch(r"[+-]?\d+", name) or any(
            ord(char) > 0xFFFF for char in name
        ):
            continue
        digits = name.lstrip("+-").lstrip("0")
        if len(digits) > 10:
            continue
        index = int(digits or "0")
        if (name.startswith("-") and index != 0) or index >= 2**31:
            continue
        if index in indexed:
            raise ConversionError(f"{key}: duplicate numbered list index {index}")
        indexed[index] = item
    return [indexed[index] for index in sorted(indexed)]


def project(parser: Hocon, value: Value, shape: Any, key: str) -> Any:
    data = value.data
    if data is INVALID:
        return None
    try:
        if isinstance(shape, dict):
            if not isinstance(data, dict):
                raise ConversionError(f"{key}: expected a table")
            items = (
                ((name, child, shape["*"]) for name, child in data.items())
                if "*" in shape
                else (
                    (name, data[name], child_shape)
                    for name, child_shape in shape.items()
                    if name in data
                )
            )
            return {
                name: project(parser, child, child_shape, f"{key}.{name}")
                for name, child, child_shape in items
                if child.data is not None
                or "*" in shape
                or key == "config.theme"
                or (key == "config" and name == "theme")
            }
        if shape is list:
            if isinstance(data, dict):
                data = numbered_items(data, key)
                if not data:
                    raise ConversionError(f"{key}: expected a list of strings")
            if not isinstance(data, list):
                raise ConversionError(f"{key}: expected a list of strings")
            return [
                project(parser, child, str, f"{key}[{index}]")
                for index, child in enumerate(data)
            ]
        if shape is int:
            limit = 2**31 if key == "config.port" else 2**63
            if isinstance(data, Scalar):
                spelling = data.spelling
                try:
                    if (
                        INTEGER.fullmatch(spelling)
                        and -(2**63) <= int(spelling) < 2**63
                    ):
                        number = int(spelling)
                    elif DECIMAL.fullmatch(spelling.strip(" \t\r\n")):
                        number = int(float(spelling))
                    else:
                        number = limit
                except (ValueError, OverflowError):
                    number = limit
                if -limit <= number < limit:
                    return number
            raise ConversionError(
                f"{key}: expected a signed {limit.bit_length() - 1}-bit integer"
            )
        if shape is bool:
            if isinstance(data, Scalar):
                spelling = data.spelling.strip(" \t\r\n").lower()
                if spelling in {"1", "true", "0", "false"}:
                    return spelling in {"1", "true"}
            raise ConversionError(f"{key}: expected true or false")
        if isinstance(data, Scalar) and (shape is str or data.is_text):
            return data.spelling
        raise ConversionError(f"{key}: expected a string")
    except ConversionError as error:
        parser.problem(value.line, str(error))
        return None


def converted(path: Path, managed: bool) -> str:
    contents = path.read_bytes()
    try:
        source = contents.decode("utf-8")
    except UnicodeDecodeError as error:
        line = contents.count(b"\n", 0, error.start) + 1
        raise ConversionError(f"{path}:{line}: expected UTF-8 HOCON") from None
    parser = Hocon(path, source)
    try:
        data = parser.parse()
        result = {} if managed else project(parser, data, OPERATOR, "config")
        roots = data.data.get("roots", Value(None, data.line))
        if managed or roots.data is not None:
            if isinstance(roots.data, dict):
                ordered = sorted(
                    roots.data.items(),
                    key=lambda item: (item[1].line, item[0].encode("utf-16-be")),
                )
                result["roots"] = {}
                for name, root in ordered:
                    fields = project(parser, root, ROOT, f"roots.{name}")
                    if fields is not None and isinstance(
                        fields.get("folderLabels"), dict
                    ):
                        fields["folderLabels"] = dict(
                            sorted(
                                fields["folderLabels"].items(),
                                key=lambda item: item[0].encode("utf-16-be"),
                            )
                        )
                    result["roots"][name] = fields
            elif roots.data is not INVALID:
                parser.problem(roots.line, "missing or invalid roots block")
        if parser.problems:
            raise ConversionError(parser.problems_text())
        return tomli_w.dumps(result)
    except RecursionError:
        parser.problem(parser.token.line, "HOCON parser recursion limit exceeded")
        raise ConversionError(parser.problems_text()) from None


def entry_exists(path: Path) -> bool:
    try:
        path.lstat()
    except FileNotFoundError:
        return False
    return True


def pending_outputs(
    directory: Path, outputs: dict[Path, str]
) -> tuple[dict[Path, str], Path | None]:
    existing = [directory / name for _, name in FILES if entry_exists(directory / name)]
    if not existing:
        return outputs, None
    if len(outputs) == len(FILES) and len(existing) == 1 and existing[0] in outputs:
        published = existing[0]
        return {
            path: text for path, text in outputs.items() if path != published
        }, published
    raise ConversionError("already exists: " + ", ".join(map(str, existing)))


def verify_published(target: Path, contents: str) -> None:
    expected = contents.encode("utf-8")
    advice = "review the existing file and move it aside before rerunning"
    if not stat.S_ISREG(target.lstat().st_mode):
        raise ConversionError(
            f"{target} already exists and is not a regular file; {advice}"
        )
    flags = (
        os.O_RDONLY
        | getattr(os, "O_NOFOLLOW", 0)
        | getattr(os, "O_NONBLOCK", 0)
        | getattr(os, "O_BINARY", 0)
    )
    with os.fdopen(os.open(target, flags), "rb") as file:
        if (
            not stat.S_ISREG(os.fstat(file.fileno()).st_mode)
            or file.read(len(expected) + 1) != expected
        ):
            raise ConversionError(
                f"{target} already exists and differs from the conversion; {advice}"
            )


def rename_new(source: Path, target: Path) -> None:
    # A plain POSIX rename can overwrite a TOML file created since the preflight.
    if sys.platform == "darwin":
        libc = ctypes.CDLL(None, use_errno=True)
        result = libc.renamex_np(
            os.fsencode(source), os.fsencode(target), ctypes.c_uint(4)
        )
    elif sys.platform.startswith("linux"):
        libc = ctypes.CDLL(None, use_errno=True)
        result = libc.renameat2(
            -100, os.fsencode(source), -100, os.fsencode(target), ctypes.c_uint(1)
        )
    elif os.name == "nt":
        source.rename(target)
        return
    else:
        raise ConversionError(
            "atomic no-replace rename is unavailable on this platform"
        )
    if result:
        code = ctypes.get_errno()
        raise OSError(code or errno.EIO, os.strerror(code or errno.EIO), target)


def publish(directory: Path, outputs: dict[Path, str]) -> None:
    pending, published = pending_outputs(directory, outputs)
    staged: dict[Path, Path] = {}
    try:
        for target, contents in pending.items():
            with NamedTemporaryFile(
                mode="wb", prefix=".plainbase-converter-", dir=directory, delete=False
            ) as temp:
                staged[target] = Path(temp.name)
                temp.write(contents.encode("utf-8"))
                temp.flush()
                os.fsync(temp.fileno())
        if published is not None:
            verify_published(published, outputs[published])
        for target, temp in tuple(staged.items()):
            rename_new(temp, target)
            del staged[target]
        if published is not None:
            try:
                verify_published(published, outputs[published])
            except (ConversionError, OSError) as error:
                raise ConversionError(f"recovery publication conflict: {error}") from None
    finally:
        for temp in staged.values():
            temp.unlink(missing_ok=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "directory", type=Path, help="directory containing the HOCON config files"
    )
    parser.add_argument(
        "--dry-run", action="store_true", help="print the TOML instead of writing files"
    )
    args = parser.parse_args()
    directory: Path = args.directory
    try:
        if not directory.is_dir():
            raise ConversionError(f"{directory}: expected a directory")
        outputs = {}
        problems = []
        for legacy, target in FILES:
            source = directory / legacy
            try:
                if not entry_exists(source):
                    backup = directory / "roots.conf.bak"
                    if legacy == "roots.conf" and backup.is_file():
                        raise ConversionError(
                            f"{source} is missing; restore it from {backup} before converting"
                        )
                    continue
                if not stat.S_ISREG(source.stat().st_mode):
                    raise ConversionError(f"{source}: expected a regular file")
                outputs[directory / target] = converted(source, legacy == "roots.conf")
            except (ConversionError, OSError, UnicodeError) as error:
                problems.append(str(error))
        if problems:
            raise ConversionError("\n".join(problems))
        if not outputs:
            raise ConversionError(
                f"{directory}: no plainbase.conf or roots.conf to convert"
            )
        if args.dry_run:
            _, published = pending_outputs(directory, outputs)
            if published is not None:
                verify_published(published, outputs[published])
            for target, contents in outputs.items():
                print(f"# {target.name}\n{contents}", end="\n" if contents else "")
        else:
            publish(directory, outputs)
    except (ConversionError, OSError, UnicodeError) as error:
        print(f"convert-config: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
