// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::{comment, extract_annotations};

const NORMATIVE: &str = "Writes MUST be ordered.";
const CODE: &str = "//= demo#REQ-1\n//# Writes MUST be ordered.\n";

fn requirements(statement: &str, evidence: &[&str]) -> serde_json::Value {
    serde_json::json!({
        "format":"partimento-requirements",
        "schema_version":1,
        "requirements":[
            {
                "id":"REQ-1",
                "target":"does-not-exist.md#unrelated",
                "statement":statement,
                "level":"MUST",
                "require":evidence,
                "source":{"path":"spec/requirements.toml","line":3}
            },
            {
                "id":"REQ-2",
                "statement":"A reply MUST be emitted.",
                "level":"MUST",
                "require":["proof"],
                "source":{"path":"spec/requirements.toml","line":10}
            }
        ]
    })
}

fn encoded_requirements(statement: &str, evidence: &[&str]) -> Vec<u8> {
    serde_json::to_vec(&requirements(statement, evidence)).unwrap()
}

fn catalog(complete: bool) -> Catalog {
    Catalog {
        version: 1,
        specifications: vec![CatalogSpec {
            name: "demo".into(),
            requirements: "pinned.json".into(),
            complete,
        }],
    }
}

fn extract(code: &str) -> Records {
    let source = SourceFile::new("same.rs", code).unwrap();
    let (annotations, errors) = comment::extract(
        &source,
        &comment::Pattern::default(),
        AnnotationType::Citation,
        None,
        comment::QuoteMode::Literal,
    );
    assert!(errors.is_empty(), "{errors:?}");
    let encoded = extract_annotations::encode(annotations.iter().map(AsRef::as_ref)).unwrap();
    serde_json::from_str(&encoded).unwrap()
}

fn run(
    raw: Records,
    code: &str,
    statement: &str,
    evidence: &[&str],
    complete: bool,
    prefix: &str,
) -> Result<json_v2::ReportV2> {
    let documents = load_catalog(catalog(complete), |_| {
        Ok(encoded_requirements(statement, evidence))
    })?;
    let cwd = ".".into();
    let report = validate(documents, raw, Some(prefix), &cwd, |path| {
        assert_eq!(path, "same.rs");
        Ok(code.as_bytes().into())
    })?;
    Ok(json_v2::ReportV2::from_report_result(&report))
}

#[test]
fn logical_identity_and_source_display_are_independent_of_rendered_path() {
    for prefix in ["caller", "provider"] {
        let report = run(
            extract(CODE),
            CODE,
            NORMATIVE,
            &["implementation"],
            false,
            prefix,
        )
        .unwrap();
        let linked: BTreeSet<_> = report
            .sources
            .linked
            .values()
            .map(|src| src.file_name.as_str())
            .collect();
        assert!(linked.contains(format!("{prefix}/same.rs").as_str()));
        assert!(linked.contains("demo/spec/requirements.toml"));
        assert!(report
            .sources
            .inline
            .values()
            .any(|src| src.file_name == "demo"));
    }
}

#[test]
fn whole_quote_rejects_non_whitespace_edits_and_changed_word_boundaries() {
    for revised in [
        "Writes MUST be ordered. Concurrent writes MUST also wait.",
        "Writes MUST be ordered!",
        "Writes must be ordered.",
        "Writes MUST be strictly ordered.",
        "Writes MUST ordered.",
        "Writes MUST beordered.",
        "Writes MUST be ord ered.",
        "Writes MUST be ordered .",
    ] {
        let error = run(extract(CODE), CODE, revised, &[], false, "source").unwrap_err();
        assert!(
            error.to_string().contains("stale or incomplete quote"),
            "{error:?}"
        );
    }
    let hyphenated = "//= demo#REQ-1\n//# Writes MUST be well-\n//# ordered.\n";
    assert!(run(
        extract(hyphenated),
        hyphenated,
        "Writes MUST be well-ordered.",
        &[],
        false,
        "source"
    )
    .unwrap_err()
    .to_string()
    .contains("stale or incomplete quote"));

    let no_quote = "//= demo#REQ-1\n";
    let error = run(extract(no_quote), no_quote, NORMATIVE, &[], false, "source").unwrap_err();
    assert!(
        error.to_string().contains("invalid logical citation"),
        "{error:?}"
    );
}

#[test]
fn wrapping_matches_without_changing_extracted_or_reported_text() {
    let code = "    //= demo#REQ-1\r\n    //# Writes MUST\r\n    //#  be ordered.\r\n    //#\r\n";
    let raw = extract(code);
    assert_eq!(raw.annotations[0].quote, "Writes MUST\n be ordered.\n");
    let span = raw.annotations[0].quote_bytes.clone();
    assert!(code[span].contains("\r\n    //#  be ordered."));
    run(raw, code, NORMATIVE, &[], false, "source").unwrap();

    let authored = "  Writes\tMUST\r\n be ordered. \r\n";
    let report = run(extract(CODE), CODE, authored, &[], false, "source").unwrap();
    assert!(report
        .sources
        .inline
        .values()
        .any(|spec| spec.contents.contains(authored)));
    let legacy = "//= p.md#REQ-1\n//# Writes MUST\n//#  be ordered.\n//#\n";
    // The raw extractor preserves whitespace for every target, while the
    // existing reporter still folds the very same source.
    assert_eq!(
        extract(legacy).annotations[0].quote,
        "Writes MUST\n be ordered.\n"
    );
    let file = SourceFile::new("legacy.rs", legacy).unwrap();
    let (annotations, errors) = comment::extract(
        &file,
        &comment::Pattern::default(),
        AnnotationType::Citation,
        None,
        comment::QuoteMode::Folded,
    );
    assert!(errors.is_empty());
    assert_eq!(
        annotations.first().unwrap().quote,
        "Writes MUST be ordered."
    );
}

#[test]
fn policy_changes_can_reuse_extraction_but_not_its_verdict() {
    let raw = extract(CODE);
    let bytes = serde_json::to_vec(&raw).unwrap();
    run(raw, CODE, NORMATIVE, &["implementation"], false, "source").unwrap();
    let read = || serde_json::from_slice(&bytes).unwrap();
    assert!(run(
        read(),
        CODE,
        NORMATIVE,
        &["implementation", "proof"],
        false,
        "source"
    )
    .is_err());
    assert!(run(read(), CODE, NORMATIVE, &["implementation"], true, "source").is_err());
    assert!(run(
        read(),
        &format!("{CODE}\nlet different_source = 1;\n"),
        NORMATIVE,
        &[],
        false,
        "source"
    )
    .unwrap_err()
    .to_string()
    .contains("stale extraction"));
}

#[test]
fn unknown_name_and_requirement_do_not_fall_back() {
    for (target, label) in [
        ("other#REQ-1", "unknown logical specification"),
        ("demo#REQ-9", "unknown requirement"),
        ("p.md#REQ-1", "unknown logical specification"),
        ("demo", "expected <specification>#<requirement>"),
    ] {
        let code = format!("//= {target}\n//# {NORMATIVE}\n");
        let err = run(extract(&code), &code, NORMATIVE, &[], false, "source").unwrap_err();
        assert!(err.to_string().contains(label), "{err:?}");
    }
}

#[test]
fn invalid_catalog_keys_and_paths_do_not_select_anything() {
    let mut duplicate = catalog(false);
    duplicate
        .specifications
        .push(catalog(false).specifications.remove(0));
    assert!(
        matches!(load_catalog(duplicate, |_| Ok(encoded_requirements(NORMATIVE, &[]))), Err(err) if err.to_string().contains("duplicate logical specification"))
    );

    let duplicated_ids = load_catalog(catalog(false), |_| {
        let mut input = requirements(NORMATIVE, &[]);
        input["requirements"][1]["id"] = "REQ-1".into();
        Ok(serde_json::to_vec(&input).unwrap())
    });
    assert!(
        matches!(duplicated_ids, Err(err) if err.to_string().contains("duplicate requirement"))
    );
    for path in ["/etc/passwd", "a/../b", "a//b", "./a", "a\\b"] {
        assert!(relative(path).is_err(), "{path}");
    }
}

#[test]
fn merge_unifies_only_identical_spec_exports() {
    use crate::report::json_v2_merge::merge_reports;

    let build = |prefix, evidence: &[&str]| {
        run(extract(CODE), CODE, NORMATIVE, evidence, false, prefix).unwrap()
    };
    let caller = build("caller", &["implementation"]);
    let provider = build("provider", &["implementation"]);
    let merged = merge_reports(vec![caller.clone(), provider]).unwrap();
    assert_eq!(merged.repositories.len(), 1);
    assert_eq!(merged.annotations.requirement.len(), 2);
    let requirements = &merged.annotations.requirement;
    assert!(requirements
        .values()
        .any(|requirement| requirement.coverage.len() == 2));
    for cite in merged.annotations.cite.values() {
        let file = &merged.sources.linked[&cite.source.src].file_name;
        assert!(file == "caller/same.rs" || file == "provider/same.rs");
    }

    // Identical normative text and authoring paths, different pinned policy.
    let changed_export = build("provider", &[]);
    let merged = merge_reports(vec![caller, changed_export]).unwrap();
    assert_eq!(merged.repositories.len(), 2);
    assert_eq!(merged.annotations.requirement.len(), 4);
}
