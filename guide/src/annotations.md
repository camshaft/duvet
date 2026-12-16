# Annotations

Duvet scans source code for special comments containing references to specification text. By default, the comment style is the following:

```rust
//= https://www.rfc-editor.org/rfc/rfc2324#section-2.1.1
//# A coffee pot server MUST accept both the BREW and POST method
//# equivalently.
```

If the default comment style is not compatible with the language being used, it can be changed in the [configuration](./config.md) with the `comment-style` field.

The default type of annotation is `implementation`, meaning the reference is implementing the cited text. The type of annotation can be changed with the `type` parameter. Duvet supports the following annotation types:

## `implementation`

The source code is aiming to implement the cited text from the specification. This is the default annotation type.

## `test`

The source code is aiming to test that the program implements the cited text correctly.

```rust
//= https://www.rfc-editor.org/rfc/rfc2324#section-2.1.1
//= type=test
//# A coffee pot server MUST accept both the BREW and POST method
//# equivalently.
#[test]
fn my_test() {
    // TODO
}
```

## `statement`

The source is a formal statement of the cited text, such as a definition or a clause of a contract: it says in logic what the cited text says in words. A statement is counted wherever an `implementation` is counted, and the reports name it `statement`. A [`proof`](#proof) of the statement is then evidence that the thing it is about meets the cited text.

```rust
//= https://www.rfc-editor.org/rfc/rfc2324#section-2.1.1
//= type=statement
//# A coffee pot server MUST accept both the BREW and POST method
//# equivalently.
```

## `proof`

The source is a machine-checked proof that the cited text holds. A proof is counted wherever a `test` is counted, and the reports name it `proof`, so that a reader can tell evidence for every input from the result of a test run.

```rust
//= https://www.rfc-editor.org/rfc/rfc2324#section-2.1.1
//= type=proof
//# A coffee pot server MUST accept both the BREW and POST method
//# equivalently.
```

A proof can say what checked it, so that a reader knows what the result rests on and can tell two independent proofs of one text apart. `checker` names the proof checker, and `model` names the model that the proof is about, such as the model of a machine or of a language. Each is written as `name` or `name@version`:

```rust
//= https://www.rfc-editor.org/rfc/rfc2324#section-2.1.1
//= type=proof
//= checker=my-checker@1.2.0
//= model=my-machine@2024.1
//# A coffee pot server MUST accept both the BREW and POST method
//# equivalently.
```

The fields are recorded as the tags `checker=my-checker@1.2.0` and `model=my-machine@2024.1` of the annotation, which the JSON and HTML reports carry. The snapshot report lists each proof with its fields, so a change of checker or of version shows in its diff:

```
TEXT[!MUST,statement,proof(checker=my-checker@1.2.0,model=my-machine@2024.1)]: A coffee pot server MUST accept both the BREW and POST method
```

A checker is known by its name, whatever its version and the case of the name: `my-checker@1.2.0`, `my-checker@2` and `My-Checker` are one checker. Two proofs of one text that name different checkers are independent evidence. A project can ask for a number of different checkers for a requirement, see [required evidence](./reports.md#required-evidence), and the [`duplicates` check](./query.md#checks) does not report such proofs as duplicates of each other.

## `implication`

The source code is both implementing and testing the cited text. This can be useful for requirements that are correct by construction. For example, let's say our specification says the following:

```
# Section

The function MUST return a 64-bit integer.
```

In a strongly-typed language, this requirement is being both implemented and tested by the compiler.

```rust
//= my-spec.md#section
//= type=implication
//# The function MUST return a 64-bit integer.
fn the_function() -> u64 {
    42
}
```

## `exception`

The source code has defined an exception for a requirement and is explicitly choosing not to implement it. This could be for various reasons. For example, let's consider the following specification:

```
# Section

Implementations MAY panic on invalid arguments.
```

In our example here, we've chosen _not_ to panic, but instead return an error. Annotations with the `exception` type can optionally provide a reason as to why the requirement is not being implemented.

```rust
//= my-spec.md#section
//= type=exception
//= reason=We prefer to return errors that can be handled by the caller.
//# Implementations MAY panic on invalid arguments.
fn the_function() -> Result<u64, Error> {
    // implementation here
}
```

## `assumption`

The cited text is taken on trust. An assumption is a requirement on the surroundings of the source code, such as its caller or the machine it runs on: the code relies on it and does nothing to establish it. An assumption is counted wherever an `exception` is counted, and the reports name it `assumption`. Its reason says why it is trusted.

```rust
//= my-spec.md#section
//= type=assumption
//= reason=The caller validates the arguments before it calls.
//# The arguments MUST be valid.
fn the_function(arguments: Arguments) -> u64 {
    // implementation here
}
```

## `todo`

Some requirements may not be currently implemented but are on the product's roadmap. Such requirements can be annotated with the `todo` type to indicate this. Optionally, the annotation can provide a tracking issue for more context/updates.

```rust
//= my-spec.md#section
//= type=todo
//= tracking-issue=1234
//# Implementations SHOULD do this thing.
```

## `spec`

The `spec` annotation type provides a way to annotate additional text in a specification that does not use the key words from [RFC 2119](https://www.rfc-editor.org/rfc/rfc2119), but is still considered as providing a requirement.

```
# Section

It's really important that implementations validate untrusted input.
```

```rust
//= my-spec.md#section
//= type=spec
//= level=MUST
//# It's really important that implementations validate untrusted input.
```

Additionally, Duvet also supports defining these requirements in `toml`:

```toml
[[spec]]
target = "my-spec.md#section"
level = "MUST"
quote = '''
It's really important that implementations validate untrusted input.
'''
```

A requirement in `toml` can say which kinds of citation it needs, with `require`, and how many different checkers have to prove it, with `checkers`. The report then fails unless each of them covers the whole text of the requirement, see [required evidence](./reports.md#required-evidence):

```toml
[[spec]]
target = "my-spec.md#section"
level = "MUST"
quote = '''
It's really important that implementations validate untrusted input.
'''
require = ["statement", "proof"]
```

## Citing for a file that cannot hold comments

Some of what implements a requirement cannot hold a comment: an object file, a binary, a generated table. A `toml` file beside it can cite for it. The `[artifact]` table names the file, by its path relative to the `toml` file, and the SHA-256 digest of the bytes that the citations were made for. Each `[[implementation]]` entry is a citation that those bytes implement the quote, with an optional `reason`:

```toml
target = "my-spec.md#section"

[artifact]
path = "decode.o"
sha256 = "c7c5c1d70c5dec4416ab6158afd0b223ef40c29b1dc1f97ed9428b94d4cadb1c"

[[implementation]]
quote = '''
The function MUST return a 64-bit integer.
'''
```

Duvet reads the artifact and reports an error where its digest differs from the one in the table, so the citations cannot outlive the bytes they were made for. In the reports, the comment of each of these citations names the artifact and its digest. The `toml` file is loaded as a requirement file, by a `[[requirement]]` pattern in the [configuration](./config.md).

## Logical specification citations

Use `spec:<name>#<requirement-id>` to cite a requirement from a structured
[Partimento](https://github.com/camshaft/partimento) export:

```rust
//= spec:transport#REQ-1
//# Writes MUST be ordered.
```

Copy the **complete** decoded requirement statement. Each additional `//#`
line starts a new line in the quotation. Duvet strips the source indentation,
comment marker, and at most one space immediately after the marker. It
treats CRLF as LF; all other whitespace, case and punctuation must match.
Use an empty `//#` line if the statement ends with a newline. Do not wrap a
single-line statement across several comment lines.

Bind each name to a version-1 `partimento requirements` JSON artifact in
`catalog.json`; use an exact artifact revision in build systems that can pin
inputs. The artifact paths are relative to the catalog, not specification
identifiers. No rendered document is read.

```json
{
  "version": 1,
  "specifications": [
    {"name": "transport", "requirements": "inputs/transport.json"}
  ]
}
```

```sh
duvet extract-annotations src/writer.rs > annotations.json
duvet validate-annotations --catalog catalog.json \
  --annotations annotations.json --output report.json
```

Validate a trusted extraction result against the same source files, relative
to the current directory. Extraction does not read the catalog, so its result
can be reused after edits to a specification or its evidence policy. By
default the validation checks the literal text of every citation and enforces
the evidence policy for cited requirements. Set `"complete": true` on a
catalog entry to require implementation coverage and declared evidence for
every requirement in that specification. Validation checks the recorded
evidence types; it does not execute tests or proof checkers.

Use the validator's exit status as the result. It writes a JSON v2 report
only on success. When separate components have identically named files, use
`--source-prefix` to give each component a distinct report path without
renaming the source files or rerunning extraction.

Report locations for requirement declarations are scoped to the digest of
the exact Partimento export. Reports from different components can merge
evidence for the same export without treating changed policies or a
same-named TOML file from another export as the same declaration.
