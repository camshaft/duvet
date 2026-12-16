// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use crate::{
    annotation::{
        Annotation, AnnotationLevel, AnnotationType, AnnotationWithId, Evidence, Required,
    },
    extract_annotations::{hex_digest, source_digest, Record, Records},
    reference::Reference,
    report::{evidence, json_v2, ReportResult, TargetReport},
    specification::{Format, Section, Specification},
    target::{Target, TargetPath},
    Result,
};
use clap::Parser;
use duvet_core::{diagnostic::IntoDiagnostic, error, file::SourceFile, hash::Hasher};
use serde::{de::DeserializeOwned, Deserialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Debug, Parser)]
pub struct ValidateAnnotations {
    /// Catalog binding logical spec names to structured Partimento exports
    #[arg(long)]
    catalog: PathBuf,

    /// The trusted JSON output of extract-annotations; sources are relative to cwd
    #[arg(long)]
    annotations: PathBuf,

    /// JSON v2 report, written only after validation succeeds
    #[arg(long)]
    output: duvet_core::path::Path,

    /// Prefix for source names in the report, not used to locate input files
    #[arg(long)]
    source_prefix: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    specifications: Vec<CatalogSpec>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogSpec {
    name: String,
    requirements: String,
    #[serde(default)]
    complete: bool,
}

#[derive(Deserialize)]
struct Partimento {
    format: String,
    schema_version: u8,
    requirements: Vec<Requirement>,
}

#[derive(Deserialize)]
struct Requirement {
    id: String,
    statement: String,
    level: String,
    require: Option<Vec<String>>,
    source: Location,
}

#[derive(Deserialize)]
struct Location {
    path: String,
    line: usize,
}

struct Document {
    complete: bool,
    source_namespace: Arc<str>,
    requirements: BTreeMap<String, Normative>,
}

struct Normative {
    statement: String,
    level: AnnotationLevel,
    evidence: BTreeSet<Evidence>,
    source: Location,
    cited: bool,
}

impl ValidateAnnotations {
    pub async fn exec(&self) -> Result {
        let catalog: Catalog = read_json(&self.catalog)?;
        let catalog_path = self.catalog.canonicalize().into_diagnostic()?;
        let catalog_root = catalog_path.parent().expect("catalog file has a parent");
        let documents = load_catalog(catalog, |path| read(&resolve(catalog_root, path)?))?;
        let root = std::env::current_dir()
            .into_diagnostic()?
            .canonicalize()
            .into_diagnostic()?;
        let annotations = read_json(&self.annotations)?;
        let prefix = self.source_prefix.as_deref();
        let download_path = ".".into();
        let report = validate(documents, annotations, prefix, &download_path, |path| {
            fs::read(resolve(&root, path)?).into_diagnostic()
        })?;
        json_v2::report(&report, &self.output)
    }
}

fn read(path: &Path) -> Result<Vec<u8>> {
    fs::read(path).map_err(|err| error!("reading {}: {err}", path.display()))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_slice(&read(path)?).map_err(|err| error!("parsing {}: {err}", path.display()))
}

fn relative(path: &str) -> Result {
    if path.contains('\\')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == ".." || part.contains(':'))
    {
        return Err(error!(
            "expected a relative path without '.' or '..': {path:?}"
        ));
    }
    Ok(())
}

fn resolve(root: &Path, path: &str) -> Result<PathBuf> {
    relative(path)?;
    let expected = root.join(path);
    let resolved = expected
        .canonicalize()
        .map_err(|err| error!("locating {path:?}: {err}"))?;
    if resolved != expected || !resolved.is_file() {
        return Err(error!(
            "expected a regular file without symlink aliases: {path:?}"
        ));
    }
    Ok(resolved)
}

fn identifier(value: &str) -> bool {
    value
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn load_catalog(
    catalog: Catalog,
    mut load: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<BTreeMap<String, Document>> {
    if catalog.version != 1 || catalog.specifications.is_empty() {
        return Err(error!(
            "expected a nonempty version-1 specification catalog"
        ));
    }
    let mut documents = BTreeMap::new();
    for entry in catalog.specifications {
        if !identifier(&entry.name) {
            return Err(error!(
                "invalid logical specification name {:?}",
                entry.name
            ));
        }
        if documents.contains_key(&entry.name) {
            return Err(error!("duplicate logical specification {:?}", entry.name));
        }
        relative(&entry.requirements)?;
        let bytes = load(&entry.requirements)?;
        let input: Partimento = serde_json::from_slice(&bytes)
            .map_err(|err| error!("parsing {:?}: {err}", entry.requirements))?;
        // These authoring paths refer to an exact export, not an available
        // checkout or web endpoint. Reuse the repository namespace so the v2
        // merge guard can distinguish pinned origins without any path guesses.
        let digest = hex_digest(&Hasher::hash(&bytes));
        let source_namespace = format!("duvet+partimento:blake3:{digest}").into();
        if input.format != "partimento-requirements"
            || input.schema_version != 1
            || input.requirements.is_empty()
        {
            return Err(error!(
                "expected a nonempty version-1 Partimento export for {}",
                entry.name
            ));
        }
        let mut requirements = BTreeMap::new();
        for req in input.requirements {
            let statement = req.statement;
            if !identifier(&req.id) || statement.trim().is_empty() || req.source.line == 0 {
                return Err(error!("invalid requirement {:?} in {}", req.id, entry.name));
            }
            relative(&req.source.path)?;
            let evidence = req
                .require
                .unwrap_or_default()
                .into_iter()
                .map(|value| value.parse())
                .collect::<Result<_>>()?;
            let normative = Normative {
                statement,
                level: req.level.parse()?,
                evidence,
                source: req.source,
                cited: false,
            };
            if requirements.insert(req.id.clone(), normative).is_some() {
                return Err(error!(
                    "duplicate requirement {:?} in {}",
                    req.id, entry.name
                ));
            }
        }
        documents.insert(
            entry.name,
            Document {
                complete: entry.complete,
                source_namespace,
                requirements,
            },
        );
    }
    Ok(documents)
}

fn validate<'a>(
    mut documents: BTreeMap<String, Document>,
    raw: Records,
    prefix: Option<&str>,
    download_path: &'a duvet_core::path::Path,
    mut load_source: impl FnMut(&str) -> Result<Vec<u8>>,
) -> Result<ReportResult<'a>> {
    if raw.version != 1 {
        return Err(error!(
            "unsupported annotation extraction version {}",
            raw.version
        ));
    }
    if let Some(prefix) = prefix {
        relative(prefix)?;
    }
    let mut annotations = BTreeSet::new();
    let mut sources = HashMap::new();
    for record in raw.annotations {
        relative(&record.source)?;
        if !sources.contains_key(&record.source) {
            let display = prefix.map_or_else(
                || record.source.clone(),
                |prefix| format!("{prefix}/{}", record.source),
            );
            let file = SourceFile::new(display.as_str(), load_source(&record.source)?)?;
            let digest = source_digest(&file);
            sources.insert(record.source.clone(), (file, digest));
        }
        let (file, digest) = &sources[&record.source];
        if &record.source_blake3 != digest {
            return Err(error!(
                "stale extraction for {:?}; extract annotations again",
                record.source
            ));
        }
        let annotation = source_annotation(record, file)?;
        let name = annotation.target_path();
        let id = annotation
            .target_section()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| {
                error!(
                    "expected <specification>#<requirement> in {}:{}",
                    annotation.source, annotation.anno_line
                )
            })?;
        let document = documents.get_mut(name).ok_or_else(|| {
            error!(
                "unknown logical specification {name:?} in {}:{}",
                annotation.source, annotation.anno_line
            )
        })?;
        let Some(requirement) = document.requirements.get_mut(id.as_ref()) else {
            return Err(error!(
                "unknown requirement {id:?} in {name:?} at {}:{}",
                annotation.source, annotation.anno_line
            ));
        };
        // Permit wrapping only at existing whitespace boundaries. The
        // legacy matcher also adjusts punctuation; neither side of this
        // comparison is rewritten or searched for a matching substring.
        if !annotation
            .quote
            .split_whitespace()
            .eq(requirement.statement.split_whitespace())
        {
            let error = error!(
                "stale or incomplete quote for {}: copy the full current requirement text from {}:{}",
                annotation.target,
                requirement.source.path,
                requirement.source.line,
            )
            .with_source_slice(annotation.original_quote.clone(), "quoted here");
            return Err(error);
        }
        requirement.cited = true;
        annotations.insert(Arc::new(annotation));
    }
    let mut targets = BTreeMap::new();
    for (name, document) in documents {
        let specification = build_document(&name, document, &mut annotations)?;
        let target = Arc::new(Target {
            path: TargetPath::Path(name.into()),
            format: Format::Auto,
        });
        targets.insert(
            target,
            TargetReport {
                references: Vec::new(),
                specification: Arc::new(specification),
                require_citations: false,
                require_tests: false,
                statuses: Default::default(),
            },
        );
    }
    for (id, annotation) in annotations.iter().enumerate() {
        let target = Target {
            path: TargetPath::Path(annotation.target_path().into()),
            format: Format::Auto,
        };
        let (target, target_report) = targets
            .get_key_value(&target)
            .expect("all logical references were checked");
        let target = target.clone();
        let section_id = annotation
            .target_section()
            .expect("logical reference requires an ID");
        let text = target_report
            .specification
            .section(&section_id)
            .and_then(Section::original_text)
            .expect("nonblank structured requirement");
        // The ID selected this exact requirement, and the whole quotation
        // was checked above. Report that exact span, not a fuzzy subrange.
        targets
            .get_mut(&target)
            .unwrap()
            .references
            .push(Reference {
                target,
                annotation: AnnotationWithId {
                    id,
                    annotation: annotation.clone(),
                },
                text,
            });
    }

    let mut report = ReportResult {
        targets,
        annotations: Arc::new(annotations),
        blob_link: None,
        issue_link: None,
        download_path,
    };
    for target in report.targets.values_mut() {
        target.references.sort();
        target.statuses.populate(&target.references);
    }
    evidence::report(&report, &[])?;
    Ok(report)
}

fn source_annotation(record: Record, file: &SourceFile) -> Result<Annotation> {
    let slice = |range: Range<usize>| {
        file.substr_range(range).ok_or_else(|| {
            error!(
                "invalid annotation span in {}:{}",
                record.source, record.line
            )
        })
    };
    let original_target = slice(record.target_bytes)?;
    let original_text = slice(record.annotation_bytes)?;
    let original_quote = slice(record.quote_bytes)?;
    let anno = record.kind.parse()?;
    if original_target.trim() != record.target
        || record.line == 0
        || matches!(anno, AnnotationType::Spec)
        || record.quote.trim().is_empty()
        || record.format.parse::<Format>()? != Format::Auto
    {
        return Err(error!(
            "invalid logical citation in {}:{}",
            record.source, record.line
        ));
    }
    Ok(Annotation {
        source: file.path().clone(),
        anno_line: record.line,
        original_target,
        original_text,
        original_quote,
        anno,
        target: record.target,
        quote: record.quote,
        comment: record.comment,
        manifest_dir: ".".into(),
        level: record.level.parse()?,
        format: Format::Auto,
        tracking_issue: record.tracking_issue,
        feature: record.feature,
        tags: record.tags,
        blob_link: None,
        required: None,
    })
}

fn build_document(
    target: &str,
    document: Document,
    annotations: &mut BTreeSet<Arc<Annotation>>,
) -> Result<Specification> {
    // The report model needs specification text with byte spans. Produce an
    // in-memory backing source directly from the structured requirements.
    let mut text = format!("{target}\n");
    let mut spans = Vec::new();
    for (id, requirement) in &document.requirements {
        let start = text.len();
        text.push_str(id);
        spans.push((
            start..text.len(),
            text.len() + 1..text.len() + 1 + requirement.statement.len(),
        ));
        text.push('\n');
        text.push_str(&requirement.statement);
        text.push('\n');
    }
    let file = SourceFile::new(target, text)?;
    let mut specification = Specification {
        title: Some(target.into()),
        ..Default::default()
    };
    for ((id, req), (heading, body)) in document.requirements.into_iter().zip(spans) {
        let heading = file.substr_range(heading).expect("range built above");
        let body = file.substr_range(body).expect("range built above");
        let mut evidence = req.evidence;
        if document.complete {
            evidence.insert(Evidence::Implementation);
        } else if !req.cited {
            evidence.clear();
        }
        annotations.insert(Arc::new(Annotation {
            source: format!("{target}/{}", req.source.path).into(),
            anno_line: req.source.line,
            original_target: heading.clone(),
            original_text: body.clone(),
            original_quote: body.clone(),
            anno: AnnotationType::Spec,
            target: format!("{target}#{id}"),
            quote: req.statement,
            comment: String::new(),
            manifest_dir: ".".into(),
            level: req.level,
            format: Format::Auto,
            tracking_issue: String::new(),
            feature: String::new(),
            tags: BTreeSet::new(),
            blob_link: Some(document.source_namespace.clone()),
            required: (!evidence.is_empty()).then_some(Required {
                evidence,
                checkers: 0,
            }),
        }));
        specification.sections.insert(
            id.clone(),
            Section {
                id: id.clone(),
                title: id,
                full_title: heading,
                lines: vec![body.into()],
            },
        );
    }
    Ok(specification)
}

#[cfg(test)]
mod tests;
