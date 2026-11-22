# Erebos for VS Code

Syntax highlighting and editor settings for Erebos (`.ers`). It is a
declarative extension: a TextMate grammar and a language configuration, with
no code and no dependencies. It is not part of the compiler, and it does not
know the language beyond what the lexer shows (see "Lexical structure" in
[`docs/reference.md`](../../docs/reference.md)).

## What it gives

- Colours for keywords, types, literals (integers in four bases, byte
  literals, byte strings), attributes (`#[copy]`), comments (`//`, `///` and
  nested `/* */`), built-in functions and operators.
- The words that are no keywords in the lexer (`memory`, `region`, `origin`,
  `size`, `code`, `data`, `stack`, `in`, `at`, `over`, `step`, `read`,
  `write`) are coloured only where the parser recognizes them, so a variable
  named `size` stays a variable.
- An icon for `.ers` files in the explorer and the editor tabs, in a light and
  a dark version (credit in [`icons/ATTRIBUTION.md`](icons/ATTRIBUTION.md)).
  VS Code shows it for icon themes that have no icon of their own for the
  language, which is the case of the default one (Seti).
- Comment toggling, bracket matching, auto-closing pairs, indentation, and
  `///` continued on a new line.

## Install

Copy this folder into VS Code's extensions folder, named
`<publisher>.<name>-<version>`, then run "Developer: Reload Window":

```powershell
Copy-Item -Recurse editors\vscode "$env:USERPROFILE\.vscode\extensions\erebos.erebos-0.1.0"
```

To update after a change to the grammar, delete that folder and copy it again.

## Try it

Open [`examples/sample.ers`](examples/sample.ers). It is a tour of the
syntax, not a program to build.

## Colours

The grammar only assigns the standard TextMate scopes (`keyword.control`,
`storage.type`, `entity.name.function`, ...), so every theme colours Erebos
without further work.

## What it does not do

There are no diagnostics, hover, completion or go to definition. Those need
the compiler to tell the editor where a name is, which is a design of its own
(see "A compiler server for AI agents" in
[`docs/roadmap.md`](../../docs/roadmap.md)).
