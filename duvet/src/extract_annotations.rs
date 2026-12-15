// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use crate::{annotation, comment, source::SourceFile, Result};
use clap::Parser;
use duvet_core::{diagnostic::IntoDiagnostic, error};
use serde::Serialize;
use std::{
    collections::HashSet,
    ops::Range,
    path::{Component, PathBuf},
    sync::Arc,
};

#[derive(Debug, Parser)]
pub struct ExtractAnnotations {
    /// Explicit source files relative to the current directory
    #[arg(required = true)]
    files: Vec<PathBuf>,

    /// Default annotation type (for example citation or test)
    #[arg(long, default_value = "citation")]
    default_type: annotation::AnnotationType,

    /// Comment pattern, as used by Duvet source selection
    #[arg(long)]
    comment_pattern: Option<String>,
}

#[derive(Serialize)]
struct Record<'a> {
    source: &'a str,
    line: usize,
    annotation_bytes: Range<usize>,
    target_bytes: Range<usize>,
    quote_bytes: Range<usize>,
    target: &'a str,
    quote: &'a str,
    kind: String,
    format: String,
    level: String,
    tags: &'a std::collections::BTreeSet<String>,
    comment: &'a str,
    tracking_issue: &'a str,
    feature: &'a str,
}

impl ExtractAnnotations {
    pub async fn exec(&self) -> Result {
        let root = std::env::current_dir()
            .into_diagnostic()?
            .canonicalize()
            .into_diagnostic()?;
        let pattern = self
            .comment_pattern
            .as_deref()
            .map(comment::Pattern::from_arg)
            .transpose()?
            .unwrap_or_default();
        let mut sources = HashSet::new();
        for path in &self.files {
            if path
                .components()
                .any(|part| !matches!(part, Component::Normal(_)))
                || path.to_str().is_none()
            {
                return Err(error!("Expected a relative UTF-8 source path: {path:?}"));
            }
            let resolved = root.join(path).canonicalize().into_diagnostic()?;
            if resolved != root.join(path) || !resolved.is_file() {
                return Err(error!(
                    "Expected a regular source file without symlinks: {path:?}"
                ));
            }
            sources.insert(SourceFile::Text {
                pattern: pattern.clone(),
                default_type: self.default_type,
                path: path.clone().into(),
                blob_link: None,
            });
        }

        // The scanner parses source only. In particular, never resolve a target
        // here: an absent or incorrect target remains input to validation.
        let annotations = annotation::query(Arc::new(sources)).await?;
        println!("{}", encode(annotations.iter().map(AsRef::as_ref))?);
        Ok(())
    }
}

fn encode<'a>(annotations: impl Iterator<Item = &'a annotation::Annotation>) -> Result<String> {
    let mut records = Vec::new();
    for annotation in annotations {
        let source = annotation
            .source
            .to_str()
            .ok_or_else(|| error!("Source path is not UTF-8"))?;
        records.push(Record {
            source,
            line: annotation.anno_line,
            annotation_bytes: annotation.original_text.range(),
            target_bytes: annotation.original_target.range(),
            quote_bytes: annotation.original_quote.range(),
            target: &annotation.target,
            quote: &annotation.quote,
            kind: annotation.anno.to_string(),
            format: annotation.format.to_string(),
            level: annotation.level.to_string(),
            tags: &annotation.tags,
            comment: &annotation.comment,
            tracking_issue: &annotation.tracking_issue,
            feature: &annotation.feature,
        });
    }
    records.sort_by(|a, b| {
        (a.source, a.annotation_bytes.start).cmp(&(b.source, b.annotation_bytes.start))
    });
    #[derive(Serialize)]
    struct Output<'a> {
        version: u8,
        annotations: Vec<Record<'a>>,
    }

    serde_json::to_string(&Output {
        version: 1,
        annotations: records,
    })
    .into_diagnostic()
}

#[cfg(test)]
mod tests {
    use super::*;
    use duvet_core::file::SourceFile;

    #[test]
    fn unresolved_annotations_keep_distinct_paths_and_stable_order() {
        let code = "//= missing.md#REQ-1\n//# Content MUST remain.\n";
        let extract = |path| {
            let file = SourceFile::new(path, code).unwrap();
            let (annotations, errors) = comment::extract(
                &file,
                &comment::Pattern::default(),
                annotation::AnnotationType::Test,
                None,
            );
            assert!(errors.is_empty());
            annotations
        };
        let a = extract("a/same.rs");
        let b = extract("b/same.rs");
        let before = encode(b.iter().chain(a.iter()).map(AsRef::as_ref)).unwrap();
        let after = encode(a.iter().chain(b.iter()).map(AsRef::as_ref)).unwrap();
        assert_eq!(before, after);
        let value: serde_json::Value = serde_json::from_str(&before).unwrap();
        assert_eq!(value["annotations"][0]["source"], "a/same.rs");
        assert_eq!(value["annotations"][1]["source"], "b/same.rs");
        assert_eq!(value["annotations"][0]["target"], "missing.md#REQ-1");
        assert_eq!(value["annotations"][0]["quote"], "Content MUST remain.");
        assert_eq!(value["annotations"][0]["kind"], "TEST");
        assert_eq!(value["annotations"][0]["target_bytes"]["start"], 4);
    }

    #[test]
    fn format_and_level_changes_are_serialized() {
        let encode_source = |format, level| {
            let input = format!("//= missing.md#REQ-1\n//= format={format}\n//= level={level}\n//# Content MUST remain.\n");
            let file = SourceFile::new("source.rs", input.as_str()).unwrap();
            let (parsed, errors) = comment::extract(
                &file,
                &comment::Pattern::default(),
                annotation::AnnotationType::Citation,
                None,
            );
            assert!(errors.is_empty());
            let json = encode(parsed.iter().map(AsRef::as_ref)).unwrap();
            serde_json::from_str::<serde_json::Value>(&json).unwrap()
        };

        let base = encode_source("auto", "AUTO");
        let mut format_only = encode_source("ietf", "AUTO");
        let mut level_only = encode_source("auto", "MUST");
        assert_eq!(base["version"], 1);
        assert_eq!(base["annotations"][0]["format"], "auto");
        assert_eq!(base["annotations"][0]["level"], "AUTO");
        assert_eq!(format_only["annotations"][0]["format"], "ietf");
        assert_eq!(level_only["annotations"][0]["level"], "MUST");
        assert_ne!(format_only, base);
        assert_ne!(level_only, base);

        // The replacements are equal-length; the output differs only by metadata.
        format_only["annotations"][0]["format"] = "auto".into();
        level_only["annotations"][0]["level"] = "AUTO".into();
        assert_eq!(format_only, base);
        assert_eq!(level_only, base);
    }
}
