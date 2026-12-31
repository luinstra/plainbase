# Unreleased

## Fixed

- Editing a page whose body uses CRLF or CR line endings throughout no longer rewrites them as LF.
- Undo in the editor no longer loses or repeats text after an edit that adds or breaks front matter,
  or after a quick Discard.
- A toolbar button no longer fails when used after Discard with text selected.
- Front matter typed or pasted at the top of a page that opened without any now stays in the text, and
  also shows in the property chips, until the page is reopened in the editor.
