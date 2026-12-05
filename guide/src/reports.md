# Reports

Duvet provides a `report` command to provide insight into requirement coverage for a project. Each report has its own [configuration](./config.md).

## HTML

The `html` report is enabled by default. It's rendered in a browser and makes it easy to explore all of the specifications being annotated and provides statuses for each requirement. Additionally, the specifications are highlighted with links back to the project's source code, which establishes a bidirectional link between source and specification.

<!-- TODO provide an example link to a report, ideally the Duvet spec report -->

## Snapshot

The `snapshot` report provides a mechanism for projects to ensure requirement coverage does not change without explicit approvals. It accomplishes this by writing a simple text file to `.duvet/snapshot.txt` that can be checked against a derived snapshot in the project's CI. If the snapshot stored in the repo doesn't match the derived snapshot, we know there was an unintentional change in requirement coverage and the CI job fails.

```console
$ duvet report --ci
 EXIT: Some(1)
   Extracting requirements
    Extracted requirements from 1 specifications
     Scanning sources
      Scanned 1 sources
      Parsing annotations
       Parsed 1 annotations
      Loading specifications
       Loaded 1 specifications
      Mapping sections
       Mapped 1 sections
     Matching references
      Matched 1 references
      Sorting references
       Sorted 1 references
      Writing .duvet/snapshot.txt

 Differences detected in .duvet/snapshot.txt:

 @@ -1 +1,3 @@
  SPECIFICATION: [Section](my-spec.md)
 +  SECTION: [Section](#section)
 +    TEXT[implementation]: here is a spec

   × .duvet/snapshot.txt
   ╰─▶ Report snapshot does not match with CI mode enabled.
```

This is what is known as a "snapshot test". Note that in order for this to work, the `snapshot.txt` file needs to be checked in to the source code's version control system, which ensures that it always tracks the state of the code.

## Required evidence

A requirement counts as complete once something cites it and something tests it, whatever their kinds. A project that holds its requirements to more than that says so with `[[evidence]]` entries in the [configuration](./config.md):

```toml
# Every MUST of the specification is stated formally and proved
[[evidence]]
target = "my-spec.md"
level = "MUST"
require = ["statement", "proof"]

# What the specification takes on trust is cited as an assumption
[[evidence]]
target = "my-spec.md#assumptions"
require = ["assumption"]
```

Each entry names the requirements that it applies to and the kinds of citation that each of them needs:

* `target` is a pattern for the path of a specification, as the snapshot report names it, with an optional `#section`. In a pattern, `*` and `**` match as they do in a `[[source]]` pattern: `*` stays within a directory, and `**` matches any number of directories. An entry without a `target` applies to every specification. An entry whose `target` matches no requirement is an error, so that a misspelled pattern does not pass for a rule.
* `level` limits the entry to the requirements at that level: `MUST`, `SHOULD` or `MAY`.
* `require` lists the evidence needed for every matched requirement. Its kinds are `implementation`, `statement`, `implication`, `test`, `proof`, `exception` and `assumption`. A string requires that exact kind across the whole text. A nested list requires full coverage by at least one of its kinds. For example, `require = ["implementation", ["test", "proof"]]` requires an implementation and either a test or a proof. Two partial citations of different kinds cannot satisfy the group even if they cover different halves of the requirement. Several citations of the same kind can together cover the full text. Each nested list must contain at least one kind.
* `checkers` is the number of different checkers that have to prove each requirement. A checker counts where the `proof` citations that name it, with [`checker`](./annotations.md#proof), cover the whole text of the requirement. A checker is known by its name, which is the part of `checker` before the `@`, whatever its case: two versions of one checker count once, and so do `my-checker` and `My-Checker`. Two proofs that name different checkers are not duplicates for the [`duplicates` check](./query.md#checks).

Where several entries match a requirement, the last one applies, alone: it has to name everything that the requirement needs. An entry with `require = []` exempts the requirements that it matches. An entry that has neither `require` nor `checkers` asks for nothing, and is an error.

A requirement can also say what it needs where it is defined, with `require` and `checkers` on its `[[spec]]` entry in a [requirement file](./annotations.md#spec). That comes before the entries of the configuration.

The requirement files that `duvet` extracts for a `[[specification]]` of the configuration are written again each time it runs. A `require` or a `checkers` that was added to one of them is kept, for the requirement that has the same text. Where the specification no longer has a requirement with that text, the extraction fails and names the entry, so that what it asks for is not dropped.

`duvet report` writes its reports and then fails, naming each requirement that lacks a kind that it needs. A kind is `missing` where no citation of that kind covers the requirement, and `partial` where such citations cover only part of its text. The text of a requirement includes the white space in it, as it does where the JSON and HTML reports count how much of a requirement is incomplete: two citations that quote the two halves of a sentence leave out the space between them, and their kind is `partial` until one of them quotes the whole text or their quotes overlap. A `partial` error names the text that is not covered. Here a test cites the requirement and no proof does:

```console
$ duvet report
 EXIT: Some(1)
     ...
     Writing .duvet/snapshot.txt
       Wrote .duvet/snapshot.txt
    Checking evidence
   × missing `proof` in section "result"
   │ of my-spec.md
     ╭─[.duvet/requirements/my-spec/result.toml:9:9]
   8 │     level = "MUST"
   9 │ ╭─▶ quote = '''
  10 │ │   The function MUST return zero.
  11 │ ├─▶ '''
     · ╰──── has `statement` and `test`
  12 │
     ╰────
   help: required by `[[evidence]]` for each MUST requirement
         of "my-spec.md"

   × encountered 1 errors while checking evidence
```

Without this check nothing in the report objects to a deleted `proof` while a `test` still cites the requirement: both count as a test.

## LCOV

`duvet report --lcov <directory>` writes one `compliance.<n>.lcov` file for each specification, for tools that read coverage in the LCOV format. A cited line of a specification has branch records (`BRDA`) in two blocks: block 0 is taken where a citation implements the line, and block 1 where a citation tests it. An `implication` and an `exception` take both. A [kind](./annotations.md) is counted in the blocks of the type that it refines.

Where a specification is cited with a kind, each of its cited lines also has a branch record in the block of that kind, which is taken where a citation of the kind covers the line:

| Block | Taken where the line has |
|-------|--------------------------|
| 0 | an implementation, an implication or an exception, of any kind |
| 1 | a test, an implication or an exception, of any kind |
| 2 | a `statement` |
| 3 | a `proof` |
| 4 | an `assumption` |

A specification that is cited without kinds has the records of blocks 0 and 1 only.
