// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use crate::{
    annotation::{
        Annotation, AnnotationLevel, AnnotationSet, AnnotationType, EvidenceClause, Required,
    },
    specification::Format,
    Error, Result,
};
use duvet_core::{
    error,
    file::{self, Slice},
    path::Path,
};
use serde::Deserialize;
use serde_spanned::Spanned;
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, sync::Arc};

pub async fn load(path: &Path) -> (AnnotationSet, Vec<Error>) {
    match Specs::from_path(path).await {
        Ok((specs, file)) => {
            let mut annotations = BTreeSet::default();
            let mut errors = vec![];

            let default_target = &specs.target;

            macro_rules! load {
                ($field:ident) => {
                    for anno in specs.$field.iter() {
                        let original_text = file.substr_range(anno.span()).unwrap();
                        match anno.clone().into_inner().into_annotation(
                            file.clone(),
                            original_text.clone(),
                            default_target,
                        ) {
                            Ok(anno) => {
                                annotations.insert(Arc::new(anno));
                            }
                            Err(err) => {
                                errors.push(err);
                            }
                        }
                    }
                };
            }

            load!(specs);
            load!(exceptions);
            load!(todos);

            // An artifact's citations hold for its bytes, so they are only
            // loaded for the bytes that the file names.
            if !specs.implementations.is_empty() {
                match Artifact::check(specs.artifact.as_ref(), &file).await {
                    Ok(artifact) => {
                        for anno in specs.implementations.iter() {
                            let original_text = file.substr_range(anno.span()).unwrap();
                            match anno.clone().into_inner().into_annotation(
                                file.clone(),
                                original_text,
                                default_target,
                                &artifact,
                            ) {
                                Ok(anno) => {
                                    annotations.insert(Arc::new(anno));
                                }
                                Err(err) => {
                                    errors.push(err);
                                }
                            }
                        }
                    }
                    Err(err) => errors.push(err),
                }
            } else if let Some(artifact) = specs.artifact.as_ref() {
                // check the digest even when nothing cites from the artifact yet
                if let Err(err) = Artifact::check(Some(artifact), &file).await {
                    errors.push(err);
                }
            }

            (Arc::new(annotations), errors)
        }
        Err(err) => (Default::default(), vec![err]),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Specs {
    target: Option<Spanned<String>>,

    #[serde(alias = "spec", default)]
    specs: Vec<Spanned<Spec>>,

    #[serde(alias = "exception", default)]
    exceptions: Vec<Spanned<Exception>>,

    #[serde(alias = "TODO", alias = "todo", default)]
    todos: Vec<Spanned<Todo>>,

    /// A file that cannot hold comments, which the `implementation` entries cite for
    artifact: Option<Artifact>,

    #[serde(alias = "implementation", default)]
    implementations: Vec<Spanned<Implementation>>,
}

impl Specs {
    async fn from_path(path: &Path) -> Result<(Arc<Self>, file::SourceFile)> {
        let file = duvet_core::vfs::read_string(path).await?;
        let specs = file.as_toml().await?;
        Ok((specs, file))
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec {
    target: Option<Spanned<String>>,
    level: Option<Spanned<String>>,
    format: Option<Spanned<String>>,
    quote: Spanned<String>,
    /// The kinds of citation that have to cover the requirement
    require: Option<Vec<Spanned<EvidenceClause<String>>>>,
    /// The number of different checkers that each have to prove the requirement
    checkers: Option<usize>,
}

impl Spec {
    fn into_annotation(
        self,
        source: file::SourceFile,
        original_text: Slice,
        default_target: &Option<Spanned<String>>,
    ) -> Result<Annotation> {
        let original_quote = source.substr_range(self.quote.span()).unwrap();

        let target = self
            .target
            .or_else(|| default_target.as_ref().cloned())
            .ok_or_else(|| error!("missing target"))?;
        let original_target = source.substr_range(target.span()).unwrap();
        let target = target.into_inner();

        let level = if let Some(value) = self.level {
            value.as_ref().parse().map_err(|err| {
                source
                    .substr_range(value.span())
                    .unwrap()
                    .error(err, "defined here")
            })?
        } else {
            AnnotationLevel::Auto
        };

        let format = if let Some(value) = self.format {
            value.as_ref().parse().map_err(|err| {
                source
                    .substr_range(value.span())
                    .unwrap()
                    .error(err, "defined here")
            })?
        } else {
            Format::Auto
        };

        let required = if self.require.is_some() || self.checkers.is_some() {
            let mut required = Required {
                checkers: self.checkers.unwrap_or_default(),
                ..Default::default()
            };
            for clause in self.require.unwrap_or_default() {
                let span = clause.span();
                required
                    .add_clause(clause.into_inner(), |name| name.parse())
                    .map_err(|err| {
                        source
                            .substr_range(span)
                            .unwrap()
                            .error(err, "defined here")
                    })?;
            }
            Some(required)
        } else {
            None
        };

        let anno_line = original_text.line_range().start;

        Ok(Annotation {
            anno_line,
            anno: AnnotationType::Spec,
            original_text,
            original_quote,
            original_target,
            target,
            quote: normalize_quote(self.quote.as_ref()),
            comment: self.quote.into_inner(),
            manifest_dir: source.path().clone(),
            feature: Default::default(),
            tags: Default::default(),
            tracking_issue: Default::default(),
            source: source.path().clone(),
            level,
            format,
            blob_link: None,
            required,
        })
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exception {
    target: Option<Spanned<String>>,
    quote: Spanned<String>,
    reason: Spanned<String>,
}

impl Exception {
    fn into_annotation(
        self,
        source: file::SourceFile,
        original_text: Slice,
        default_target: &Option<Spanned<String>>,
    ) -> Result<Annotation> {
        let original_quote = source.substr_range(self.quote.span()).unwrap();

        let target = self
            .target
            .or_else(|| default_target.as_ref().cloned())
            .ok_or_else(|| error!("missing target"))?;
        let original_target = source.substr_range(target.span()).unwrap();
        let target = target.into_inner();

        let anno_line = original_text.line_range().start;

        Ok(Annotation {
            anno_line,
            anno: AnnotationType::Exception,
            original_text,
            original_quote,
            original_target,
            target,
            quote: normalize_quote(self.quote.as_ref()),
            comment: self.reason.into_inner(),
            manifest_dir: source.path().clone(),
            feature: Default::default(),
            tags: Default::default(),
            tracking_issue: Default::default(),
            source: source.path().clone(),
            level: AnnotationLevel::Auto,
            format: Format::Auto,
            blob_link: None,
            required: None,
        })
    }
}

/// A file that cannot hold comments, such as an object file, named with the
/// digest of the bytes that the citations were made for
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Artifact {
    /// The path of the artifact, relative to the directory of the TOML file
    path: Spanned<String>,
    /// The SHA-256 digest of the artifact, in hexadecimal
    sha256: Spanned<String>,
}

impl Artifact {
    /// Checks that the artifact has the digest that the file names, and
    /// returns a description of the artifact for its citations
    async fn check(artifact: Option<&Self>, source: &file::SourceFile) -> Result<String> {
        let Some(artifact) = artifact else {
            return Err(error!(
                "an `implementation` entry cites for a file that cannot hold comments, so {} needs an `[artifact]` table with the `path` and the `sha256` of that file",
                source.path().display()
            ));
        };

        let dir = source.path().parent().unwrap_or(std::path::Path::new(""));
        let path: Path = dir.join(artifact.path.as_ref()).into();

        let contents = duvet_core::vfs::read_file(path.clone())
            .await
            .map_err(|err| {
                source
                    .substr_range(artifact.path.span())
                    .unwrap()
                    .error(err, "the artifact could not be read")
            })?;

        let actual = Sha256::digest(&contents[..])
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let expected = artifact.sha256.as_ref().trim().to_ascii_lowercase();

        if actual != expected {
            return Err(source.substr_range(artifact.sha256.span()).unwrap().error(
                error!(
                    "the artifact {} has the SHA-256 digest {actual}, and its citations were made for {expected}",
                    path.display()
                ),
                "the digest that the citations were made for",
            ));
        }

        Ok(format!("{} sha256:{actual}", artifact.path.as_ref()))
    }
}

/// A citation for the artifact: the bytes of the artifact implement the quote
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Implementation {
    target: Option<Spanned<String>>,
    quote: Spanned<String>,
    reason: Option<Spanned<String>>,
}

impl Implementation {
    fn into_annotation(
        self,
        source: file::SourceFile,
        original_text: Slice,
        default_target: &Option<Spanned<String>>,
        artifact: &str,
    ) -> Result<Annotation> {
        let original_quote = source.substr_range(self.quote.span()).unwrap();

        let target = self
            .target
            .or_else(|| default_target.as_ref().cloned())
            .ok_or_else(|| error!("missing target"))?;
        let original_target = source.substr_range(target.span()).unwrap();
        let target = target.into_inner();

        let anno_line = original_text.line_range().start;

        // the comment names the bytes that the citation holds for
        let comment = match self.reason {
            Some(reason) => format!("{artifact}: {}", reason.into_inner()),
            None => artifact.to_string(),
        };

        Ok(Annotation {
            anno_line,
            anno: AnnotationType::Citation,
            original_text,
            original_quote,
            original_target,
            target,
            quote: normalize_quote(self.quote.as_ref()),
            comment,
            manifest_dir: source.path().clone(),
            feature: Default::default(),
            tags: Default::default(),
            tracking_issue: Default::default(),
            source: source.path().clone(),
            level: AnnotationLevel::Auto,
            format: Format::Auto,
            blob_link: None,
            required: None,
        })
    }
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Todo {
    target: Option<Spanned<String>>,
    quote: Spanned<String>,
    feature: Option<Spanned<String>>,
    #[serde(alias = "tracking-issue")]
    tracking_issue: Option<Spanned<String>>,
    reason: Option<Spanned<String>>,
    #[serde(default)]
    tags: BTreeSet<String>,
}

impl Todo {
    fn into_annotation(
        self,
        source: file::SourceFile,
        original_text: Slice,
        default_target: &Option<Spanned<String>>,
    ) -> Result<Annotation> {
        let original_quote = source.substr_range(self.quote.span()).unwrap();

        let target = self
            .target
            .or_else(|| default_target.as_ref().cloned())
            .ok_or_else(|| error!("missing target"))?;
        let original_target = source.substr_range(target.span()).unwrap();
        let target = target.into_inner();

        let anno_line = original_text.line_range().start;

        Ok(Annotation {
            anno_line,
            anno: AnnotationType::Todo,
            original_text,
            original_quote,
            original_target,
            target,
            quote: normalize_quote(self.quote.as_ref()),
            comment: self.reason.map(|v| v.into_inner()).unwrap_or_default(),
            manifest_dir: source.path().clone(),
            source: source.path().clone(),
            tags: self.tags,
            feature: self.feature.map(|v| v.into_inner()).unwrap_or_default(),
            tracking_issue: self
                .tracking_issue
                .map(|v| v.into_inner())
                .unwrap_or_default(),
            level: AnnotationLevel::Auto,
            format: Format::Auto,
            blob_link: None,
            required: None,
        })
    }
}

fn normalize_quote(s: &str) -> String {
    s.lines().fold(String::new(), |mut s, l| {
        let l = l.trim();
        if !l.is_empty() && !s.is_empty() {
            s.push(' ');
        }
        s.push_str(l);
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quote_normalizing() {
        let sample = r"
        A
        B
        C
        ";
        assert_eq!(normalize_quote(sample), "A B C",);
    }

    #[test]
    fn test_quote_normalizing_with_empty_lines() {
        let sample = r"
            A:

            * B

            * C
              D
        ";
        assert_eq!(normalize_quote(sample), "A: * B * C D",);
    }

    /// The SHA-256 digest of the bytes `artifact`
    const DIGEST: &str = "c7c5c1d70c5dec4416ab6158afd0b223ef40c29b1dc1f97ed9428b94d4cadb1c";

    /// Loads `toml` as a file beside an artifact that holds the bytes `artifact`
    async fn load_beside_artifact(name: &str, toml: &str) -> (AnnotationSet, Vec<String>) {
        let dir =
            std::env::temp_dir().join(format!("duvet-artifact-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let artifact = dir.join("code.bin");
        let path = dir.join("code.bin.toml");
        std::fs::write(&artifact, b"artifact").unwrap();
        std::fs::write(&path, toml).unwrap();

        let (annotations, errors) = load(&path.clone().into()).await;

        std::fs::remove_file(&artifact).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();

        let errors = errors.into_iter().map(|error| error.to_string()).collect();
        (annotations, errors)
    }

    #[tokio::test]
    async fn artifact_implementation() {
        let toml = format!(
            r#"
target = "https://example.com/spec.txt"

[artifact]
path = "code.bin"
sha256 = "{DIGEST}"

[[implementation]]
quote = "Here is my citation"

[[implementation]]
target = "https://example.com/other.txt"
quote = "Here is another"
reason = "The bytes were proved to do this"
"#
        );
        let (annotations, errors) = load_beside_artifact("implementation", &toml).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(annotations.len(), 2);
        for annotation in annotations.iter() {
            assert_eq!(annotation.anno, AnnotationType::Citation);
            if annotation.target == "https://example.com/spec.txt" {
                assert_eq!(annotation.quote, "Here is my citation");
                assert_eq!(annotation.comment, format!("code.bin sha256:{DIGEST}"));
            } else {
                assert_eq!(annotation.target, "https://example.com/other.txt");
                assert_eq!(
                    annotation.comment,
                    format!("code.bin sha256:{DIGEST}: The bytes were proved to do this")
                );
            }
        }
    }

    #[tokio::test]
    async fn artifact_digest_is_case_insensitive() {
        let toml = format!(
            r#"
target = "https://example.com/spec.txt"

[artifact]
path = "code.bin"
sha256 = "{}"

[[implementation]]
quote = "Here is my citation"
"#,
            DIGEST.to_ascii_uppercase()
        );
        let (annotations, errors) = load_beside_artifact("uppercase", &toml).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(annotations.len(), 1);
    }

    #[tokio::test]
    async fn artifact_changed() {
        let toml = r#"
target = "https://example.com/spec.txt"

[artifact]
path = "code.bin"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"

[[implementation]]
quote = "Here is my citation"
"#;
        let (annotations, errors) = load_beside_artifact("changed", toml).await;
        assert!(
            annotations.is_empty(),
            "a changed artifact has no citations"
        );
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("has the SHA-256 digest"), "{errors:?}");
        assert!(errors[0].contains(DIGEST), "{errors:?}");
    }

    #[tokio::test]
    async fn artifact_changed_without_citations() {
        let toml = r#"
[artifact]
path = "code.bin"
sha256 = "0000000000000000000000000000000000000000000000000000000000000000"
"#;
        let (annotations, errors) = load_beside_artifact("changed-alone", toml).await;
        assert!(annotations.is_empty());
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[tokio::test]
    async fn artifact_missing() {
        let toml = format!(
            r#"
target = "https://example.com/spec.txt"

[artifact]
path = "other.bin"
sha256 = "{DIGEST}"

[[implementation]]
quote = "Here is my citation"
"#
        );
        let (annotations, errors) = load_beside_artifact("missing", &toml).await;
        assert!(annotations.is_empty());
        assert_eq!(errors.len(), 1, "{errors:?}");
    }

    #[tokio::test]
    async fn implementation_without_artifact() {
        let toml = r#"
target = "https://example.com/spec.txt"

[[implementation]]
quote = "Here is my citation"
"#;
        let (annotations, errors) = load_beside_artifact("no-artifact", toml).await;
        assert!(annotations.is_empty());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("[artifact]"), "{errors:?}");
    }

    #[tokio::test]
    async fn spec_require() {
        let toml = r#"
target = "https://example.com/spec.txt"

[[spec]]
level = "MUST"
quote = "Here is a requirement"
require = ["statement", "proof"]

[[spec]]
quote = "Here is another"
require = []

[[spec]]
quote = "Here is a third"

[[spec]]
quote = "Here is a fourth"
checkers = 2
"#;
        let (annotations, errors) = load_beside_artifact("require", toml).await;
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(annotations.len(), 4);
        for annotation in annotations.iter() {
            let required = annotation.required.as_ref().map(|required| {
                let evidence = required.evidence.iter();
                evidence.map(|evidence| evidence.name()).collect::<Vec<_>>()
            });
            let checkers = annotation
                .required
                .as_ref()
                .map(|required| required.checkers);
            match annotation.quote.as_str() {
                "Here is a requirement" => {
                    assert_eq!(required, Some(vec!["statement", "proof"]));
                    assert_eq!(checkers, Some(0));
                }
                "Here is another" => assert_eq!(required, Some(vec![])),
                "Here is a fourth" => {
                    assert_eq!(required, Some(vec![]));
                    assert_eq!(checkers, Some(2));
                }
                _ => assert_eq!(required, None),
            }
        }
    }

    #[tokio::test]
    async fn spec_require_invalid() {
        let toml = r#"
target = "https://example.com/spec.txt"

[[spec]]
quote = "Here is a requirement"
require = ["prove"]
"#;
        let (annotations, errors) = load_beside_artifact("require-invalid", toml).await;
        assert!(annotations.is_empty());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("Invalid evidence"), "{errors:?}");
    }

    #[tokio::test]
    async fn spec_require_alternative() {
        let toml = r#"
target = "sample.md#sum"
[[spec]]
quote = "The sum MUST match."
require = ["implementation", ["test", "proof"]]
"#;
        let (annotations, errors) = load_beside_artifact("alternatives", toml).await;
        assert!(errors.is_empty(), "{errors:?}");
        let needed = annotations
            .iter()
            .next()
            .unwrap()
            .required
            .as_ref()
            .unwrap();
        use crate::annotation::Evidence::{Implementation, Proof, Test};
        assert_eq!(needed.evidence, [Implementation].into_iter().collect());
        assert_eq!(
            needed.alternatives,
            [[Test, Proof].into_iter().collect()].into_iter().collect()
        );
    }
}
