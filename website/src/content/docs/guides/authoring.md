---
title: Authoring parsers
description: The four-step loop for teaching abmx a new receipt or statement template.
---

`abmx` ships no bank parsers. A parser is a Lua script in your corpus,
`~/.config/abmx/parsers/<id>/parser.lua`, and the loop is the same for receipts
and statements. Standard `.lua` means tree-sitter highlighting and
`lua-language-server` completion work without a plugin.

## The four steps

1. **Make sure the mail is discovered.** gmailctl must apply the label under
   `[receipts].prefix` or `[statements].prefix`, and the label must not be in the
   matching `ignore` list. `abmx status` shows the sections.
2. **Download evidence.**
   ```bash
   abmx samples
   ```
   Receipt samples go to `~/.config/abmx/samples/receipts/<id>/`; statement PDFs
   to `~/.config/abmx/samples/statements/<id>/`. The command samples every
   non-ignored label under both prefixes, mapped or not. Narrow it with
   `abmx receipt samples --label …` or `abmx statement samples --label …`.
3. **Install the skills.**
   ```bash
   abmx skill install
   ```
4. **Ask the agent.**
   ```text
   help me create receipt parsers for all my transaction emails, use the abmx parser authoring skill
   help me create statement parsers for all my statement emails, use the abmx parser authoring skill
   ```

The agent reads the samples, writes the script, and verifies it against
fixtures. It should not touch the ledger or the account mappings; that stays
yours.

## Pick the kind

- [Receipt parsers](/guides/authoring-receipts/) — one email, one or more
  transactions.
- [Statement parsers](/guides/authoring-statements/) — one PDF, many rows, with
  arithmetic verification.

The formats are in [Parser spec](/reference/parser-spec/) and
[Statement spec](/reference/statement-spec/).

## Editor support

Parsers are ordinary `.lua` files, so `tree-sitter-lua` highlighting and
`lua-language-server` diagnostics work without a plugin. `abmx parser init`
writes `abmx-api.lua` beside `parser.lua`; open the parser directory (or the
corpus root) in LuaLS and `ctx:` / `doc:` methods complete from that stub.

## Why scripts instead of a schema

A declarative parser is pleasant until a template needs state: a period printed
as a month name, a running balance printed only on the last row of a date group,
several transactions in one email. Adding a field per case turns the schema into
a language without functions or tests. A small sandboxed language is the honest
version of that.

The safety that made the old schema trustworthy is not in the data format; it is
in the contract. Scripts return observations. The host assigns identity and
strictness, and the statement verifier owns the arithmetic. A parser cannot
assert that it is correct.

## Migrating from Rhai

`parser.rhai` is no longer loaded. Rename the file to `parser.lua`, then port:

| Rhai | Lua |
| --- | --- |
| `fn meta() { ... }` | `function meta() return { ... } end` |
| `#{ key: value }` | `{ key = value }` |
| `["a", "b"]` | `{ "a", "b" }` |
| backtick regex `` `\d+` `` | long string `[[\d+]]` or `[=[\d+]=]` |
| `ctx.text_in("X")` | `ctx:text_in("X")` |
| `let` / `for x in arr` | `local` / `for _, x in ipairs(arr)` |
| last expression as return | explicit `return` |
| `if ... { } else { }` expression | precompute a local with `if` |
| `()` missing value | `nil` |
| `block_in(label, 0)` | `block_in(label, 1)` (1-based) |

Also set `api = 2`. `abmx parser init` writes an `abmx-api.lua` stub beside the
script so LuaLS completes `ctx:` and `doc:` methods.
