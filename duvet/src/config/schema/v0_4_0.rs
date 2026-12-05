// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use crate::{
    annotation::{self, AnnotationLevel, AnnotationType},
    config,
    target::{Target, TargetPath},
};
use duvet_core::{diagnostic::IntoDiagnostic, error, path::Path, Result};
use serde::Deserialize;
use std::sync::Arc;

use super::TemplatedString;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Schema {
    #[serde(default, rename = "source")]
    pub sources: Arc<[Source]>,

    #[serde(default, rename = "requirement")]
    pub requirements: Arc<[Requirement]>,

    #[serde(default)]
    pub report: Arc<Report>,

    #[serde(default, rename = "specification")]
    pub specifications: Arc<[Specification]>,

    #[serde(default)]
    pub evidence: Arc<[Evidence]>,

    #[serde(rename = "$schema")]
    _schema: Option<Arc<str>>,
}

impl Schema {
    pub fn load_sources(&self, sources: &mut Vec<config::Source>, root: &Path) -> Result {
        for source in self.sources.iter() {
            sources.push(config::Source {
                // TODO add context to error
                pattern: source.pattern.parse().into_diagnostic()?,
                comment_style: (&source.comment_style).into(),
                default_type: source.default_type.into(),
                root: root.clone(),
                blob_link: source.blob_link.as_ref().map(From::from),
            });
        }

        Ok(())
    }

    pub fn load_requirements(
        &self,
        requirements: &mut Vec<config::Requirement>,
        root: &Path,
    ) -> Result {
        // include several default paths
        for pattern in [
            ".duvet/requirements/**/*.toml",
            ".duvet/todos/**/*.toml",
            ".duvet/exceptions/**/*.toml",
        ] {
            requirements.push(config::Requirement {
                pattern: pattern.parse().into_diagnostic()?,
                root: root.clone(),
            })
        }

        for requirement in self.requirements.iter() {
            requirements.push(config::Requirement {
                // TODO add context to error
                pattern: requirement.pattern.parse().into_diagnostic()?,
                root: root.clone(),
            });
        }

        Ok(())
    }

    pub fn load_specifications(
        &self,
        specifications: &mut Vec<config::Specification>,
        _root: &Path,
    ) -> Result {
        for spec in self.specifications.iter() {
            let path = spec.source.parse::<TargetPath>()?;
            let format = spec
                .format
                .map(From::from)
                .unwrap_or_else(|| crate::specification::Format::Auto);

            let target = Target { path, format }.into();
            specifications.push(config::Specification { target });
        }

        Ok(())
    }

    pub fn load_evidence(&self, evidence: &mut Vec<config::Evidence>, _root: &Path) -> Result {
        for entry in self.evidence.iter() {
            let mut required = annotation::Required {
                checkers: entry.checkers.unwrap_or_default(),
                ..Default::default()
            };
            for clause in entry.require.iter().flatten() {
                required.add_clause(clause.clone(), |kind| Ok(kind.into()))?;
            }

            let rule = config::Evidence::new(
                entry.target.as_deref(),
                entry.level.map(From::from),
                required,
            )?;

            // The last entry that matches a requirement applies, so an entry that asks for
            // nothing would exempt the requirements that it matches, and nothing would say
            // so. An entry that is meant to exempt them says `require = []`.
            if entry.require.is_none() && entry.checkers.is_none() {
                let mut message =
                    "`[[evidence]]` asks for nothing: it needs `require`, `checkers` or both"
                        .to_string();
                let entry = rule.entry();
                if !entry.is_empty() {
                    message.push('\n');
                    message.push_str(&entry);
                }
                return Err(error!("{message}")
                    .with_help("`require = []` exempts the requirements that the entry matches"));
            }

            evidence.push(rule);
        }

        Ok(())
    }

    pub fn download_path(&self, config: &Path, _root: &Path) -> Path {
        config.parent().unwrap().join("specifications").into()
    }

    pub fn requirements_path(&self, config: &Path, _root: &Path) -> Path {
        config.parent().unwrap().join("requirements").into()
    }

    pub fn report(&self, _config: &Path, _root: &Path) -> config::Report {
        (&*self.report).into()
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Source {
    pub pattern: String,
    #[serde(default, rename = "comment-style")]
    pub comment_style: CommentStyle,
    #[serde(rename = "type", default)]
    pub default_type: DefaultType,
    #[serde(default, rename = "blob-link")]
    pub blob_link: Option<TemplatedString>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub enum DefaultType {
    #[default]
    #[serde(rename = "implementation")]
    Implementation,
    #[serde(rename = "spec")]
    Spec,
    #[serde(rename = "test")]
    Test,
    #[serde(rename = "exception")]
    Exception,
    #[serde(rename = "todo")]
    Todo,
    #[serde(rename = "implication")]
    Implication,
}

impl From<DefaultType> for AnnotationType {
    fn from(value: DefaultType) -> Self {
        match value {
            DefaultType::Implementation => Self::Citation,
            DefaultType::Spec => Self::Spec,
            DefaultType::Test => Self::Test,
            DefaultType::Todo => Self::Todo,
            DefaultType::Exception => Self::Exception,
            DefaultType::Implication => Self::Implication,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct CommentStyle {
    #[serde(default = "default_meta")]
    pub meta: Arc<str>,
    #[serde(default = "default_content")]
    pub content: Arc<str>,
}

fn default_meta() -> Arc<str> {
    Arc::from("//=")
}

fn default_content() -> Arc<str> {
    Arc::from("//#")
}

impl Default for CommentStyle {
    fn default() -> Self {
        Self {
            meta: default_meta(),
            content: default_content(),
        }
    }
}

impl From<&CommentStyle> for crate::comment::Pattern {
    fn from(value: &CommentStyle) -> Self {
        Self {
            meta: value.meta.clone(),
            content: value.content.clone(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Requirement {
    pub pattern: String,
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Report {
    #[serde(default)]
    pub html: Option<HtmlReport>,
    #[serde(default)]
    pub json: Option<JsonReport>,
    #[serde(default)]
    pub snapshot: Option<SnapshotReport>,
}

impl From<&Report> for config::Report {
    fn from(value: &Report) -> Self {
        Self {
            html: value
                .html
                .as_ref()
                .map(From::from)
                .unwrap_or_else(|| (&HtmlReport::default()).into()),
            json: value
                .json
                .as_ref()
                .map(From::from)
                .unwrap_or_else(|| (&JsonReport::default()).into()),
            snapshot: value
                .snapshot
                .as_ref()
                .map(From::from)
                .unwrap_or_else(|| (&SnapshotReport::default()).into()),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct HtmlReport {
    #[serde(default = "HtmlReport::default_enabled")]
    pub enabled: bool,
    #[serde(default = "HtmlReport::default_path")]
    pub path: String,
    #[serde(default, rename = "blob-link")]
    pub blob_link: Option<TemplatedString>,
    #[serde(default, rename = "issue-link")]
    pub issue_link: Option<TemplatedString>,
}

impl Default for HtmlReport {
    fn default() -> Self {
        Self {
            enabled: Self::default_enabled(),
            path: Self::default_path(),
            blob_link: None,
            issue_link: None,
        }
    }
}

impl HtmlReport {
    fn default_enabled() -> bool {
        true
    }

    fn default_path() -> String {
        ".duvet/reports/report.html".into()
    }
}

impl From<&HtmlReport> for config::HtmlReport {
    fn from(value: &HtmlReport) -> Self {
        Self {
            enabled: value.enabled,
            path: value.path.as_str().into(),
            issue_link: value.issue_link.as_ref().map(From::from),
            blob_link: value.blob_link.as_ref().map(From::from),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct JsonReport {
    #[serde(default = "JsonReport::default_enabled")]
    pub enabled: bool,
    #[serde(default = "JsonReport::default_path")]
    pub path: String,
}

impl Default for JsonReport {
    fn default() -> Self {
        Self {
            enabled: Self::default_enabled(),
            path: Self::default_path(),
        }
    }
}

impl JsonReport {
    fn default_enabled() -> bool {
        false
    }

    fn default_path() -> String {
        ".duvet/reports/report.json".into()
    }
}

impl From<&JsonReport> for config::JsonReport {
    fn from(value: &JsonReport) -> Self {
        Self {
            enabled: value.enabled,
            path: value.path.as_str().into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct SnapshotReport {
    #[serde(default = "SnapshotReport::default_enabled")]
    pub enabled: bool,
    #[serde(default = "SnapshotReport::default_path")]
    pub path: String,
}

impl Default for SnapshotReport {
    fn default() -> Self {
        Self {
            enabled: Self::default_enabled(),
            path: Self::default_path(),
        }
    }
}

impl SnapshotReport {
    fn default_enabled() -> bool {
        false
    }

    fn default_path() -> String {
        ".duvet/snapshot.txt".into()
    }
}

impl From<&SnapshotReport> for config::SnapshotReport {
    fn from(value: &SnapshotReport) -> Self {
        Self {
            enabled: value.enabled,
            path: value.path.as_str().into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Specification {
    #[serde(default)]
    pub source: String,
    pub format: Option<SpecificationFormat>,
}

#[derive(Copy, Clone, Debug, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub enum SpecificationFormat {
    #[serde(rename = "ietf", alias = "IETF")]
    Ietf,
    #[serde(rename = "markdown", alias = "md")]
    Markdown,
}

impl From<SpecificationFormat> for crate::specification::Format {
    fn from(value: SpecificationFormat) -> Self {
        match value {
            SpecificationFormat::Ietf => Self::Ietf,
            SpecificationFormat::Markdown => Self::Markdown,
        }
    }
}

/// Says which evidence the requirements of some specifications need
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub struct Evidence {
    /// A pattern for the path of the specifications, with an optional `#section`
    pub target: Option<String>,
    /// Only applies to the requirements at this level
    pub level: Option<Level>,
    /// Each item is required. A nested list accepts any one kind covering the whole requirement.
    pub require: Option<Vec<annotation::EvidenceClause<EvidenceKind>>>,
    /// The number of different checkers that each have to prove each of the requirements
    pub checkers: Option<usize>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub enum Level {
    #[serde(rename = "MUST")]
    Must,
    #[serde(rename = "SHOULD")]
    Should,
    #[serde(rename = "MAY")]
    May,
}

impl From<Level> for AnnotationLevel {
    fn from(value: Level) -> Self {
        match value {
            Level::Must => Self::Must,
            Level::Should => Self::Should,
            Level::May => Self::May,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
pub enum EvidenceKind {
    #[serde(rename = "implementation")]
    Implementation,
    #[serde(rename = "statement")]
    Statement,
    #[serde(rename = "implication")]
    Implication,
    #[serde(rename = "test")]
    Test,
    #[serde(rename = "proof")]
    Proof,
    #[serde(rename = "exception")]
    Exception,
    #[serde(rename = "assumption")]
    Assumption,
}

impl From<EvidenceKind> for annotation::Evidence {
    fn from(value: EvidenceKind) -> Self {
        match value {
            EvidenceKind::Implementation => Self::Implementation,
            EvidenceKind::Statement => Self::Statement,
            EvidenceKind::Implication => Self::Implication,
            EvidenceKind::Test => Self::Test,
            EvidenceKind::Proof => Self::Proof,
            EvidenceKind::Exception => Self::Exception,
            EvidenceKind::Assumption => Self::Assumption,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_test() {
        let schema: Schema = serde_json::from_value(serde_json::json!({
            "evidence": [
                { "target": "my-spec.md", "level": "MUST", "require": ["statement", "proof"] },
                { "require": ["assumption"] },
                { "target": "my-spec.md#result", "checkers": 2 },
            ],
        }))
        .unwrap();

        let mut evidence = vec![];
        schema
            .load_evidence(&mut evidence, &Path::from("."))
            .unwrap();
        assert_eq!(evidence.len(), 3);
        assert_eq!(
            evidence[0].to_string(),
            "each MUST requirement of \"my-spec.md\""
        );
        assert_eq!(evidence[1].to_string(), "each requirement");
    }

    /// An entry that asks for nothing is an error: it would exempt what it matches
    #[test]
    fn evidence_empty_entry_test() {
        let load = |entry: serde_json::Value| {
            let schema: Schema =
                serde_json::from_value(serde_json::json!({ "evidence": [entry] })).unwrap();
            let mut evidence = vec![];
            schema
                .load_evidence(&mut evidence, &Path::from("."))
                .map(|()| evidence)
        };

        for entry in [
            serde_json::json!({}),
            serde_json::json!({ "target": "my-spec.md" }),
            serde_json::json!({ "target": "my-spec.md#result", "level": "MUST" }),
        ] {
            let error = load(entry.clone()).unwrap_err();
            assert!(
                error.to_string().contains("asks for nothing"),
                "{entry}: {error}"
            );
        }

        // an entry that says what it asks for is accepted, and `require = []` exempts
        for entry in [
            serde_json::json!({ "target": "my-spec.md", "require": [] }),
            serde_json::json!({ "target": "my-spec.md", "checkers": 2 }),
            serde_json::json!({ "require": ["proof"], "checkers": 0 }),
        ] {
            assert_eq!(load(entry.clone()).unwrap().len(), 1, "{entry}");
        }
    }

    #[test]
    fn evidence_unknown_kind_test() {
        let error = serde_json::from_value::<Schema>(serde_json::json!({
            "evidence": [{ "require": ["prove"] }],
        }))
        .unwrap_err();
        assert!(error.to_string().contains("unknown variant"), "{error}");
    }

    #[test]
    fn evidence_alternative_test() {
        let load = |require| {
            serde_json::from_value::<Schema>(serde_json::json!({
                "evidence": [{ "require": require }]
            }))
        };
        assert!(load(serde_json::json!(["implementation", ["test", "proof"]])).is_ok());
        assert!(load(serde_json::json!([[]]))
            .unwrap_err()
            .to_string()
            .contains("at least one"));
        assert!(load(serde_json::json!([["prove", "test"]]))
            .unwrap_err()
            .to_string()
            .contains("unknown variant"));
    }

    #[test]
    fn schema_test() {
        let mut schema = schemars::schema_for!(Schema);

        schema.insert(
            "title".to_string(),
            serde_json::Value::String("Duvet Configuration".to_string()),
        );

        schema.insert(
            "$id".to_string(),
            serde_json::Value::String(
                "https://awslabs.github.io/duvet/config/v0.4.0.json".to_string(),
            ),
        );

        duvet_core::artifact::sync(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../config/v0.4.0.json"),
            serde_json::to_string_pretty(&schema).unwrap(),
        );

        schema.insert(
            "$id".to_string(),
            serde_json::Value::String(
                "https://awslabs.github.io/duvet/config/v0.4.json".to_string(),
            ),
        );
        duvet_core::artifact::sync(
            concat!(env!("CARGO_MANIFEST_DIR"), "/../config/v0.4.json"),
            serde_json::to_string_pretty(&schema).unwrap(),
        );
    }
}
