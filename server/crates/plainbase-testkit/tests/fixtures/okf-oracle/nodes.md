---
type: &kind !!str 42
title: "A: \"quote\" \\ café 😀\n"
aliased: *kind
implicit: ! "42"
folded: "LineBreak"
escaped: "Line\NBreak"
mixed: "Line    Break\NEnd"
[compound, key]: ignored for scalar lookup
duplicate: first
duplicate: second
mapping:
  nested_only: This is not a root key.
---

type: This is Markdown body content.
