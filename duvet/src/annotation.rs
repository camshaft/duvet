// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use crate::{
    source::SourceFile,
    specification::Format,
    target::{SpecificationMap, Target, TargetSet},
    Error, Result,
};
use core::{
    fmt,
    ops::{self, Range},
    str::FromStr,
};
use duvet_core::{diagnostic::IntoDiagnostic, error, file::Slice, path::Path, query};
use serde::Serialize;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

pub type AnnotationSet = Arc<BTreeSet<Arc<Annotation>>>;

pub type AnnotationReferenceMapKey = (Arc<Target>, Option<Arc<str>>);
pub type AnnotationReferenceMapValue = Arc<[AnnotationWithId]>;
pub type AnnotationReferenceMap =
    Arc<HashMap<AnnotationReferenceMapKey, AnnotationReferenceMapValue>>;

pub async fn specifications(
    annotations: AnnotationSet,
    spec_path: Path,
) -> Result<SpecificationMap> {
    let mut targets = TargetSet::new();
    for anno in annotations.iter() {
        targets.insert(anno.target()?);
    }

    let specs = crate::target::query(&targets, spec_path).await?;

    Ok(specs)
}

#[query]
pub async fn query(sources: Arc<HashSet<SourceFile>>) -> Result<AnnotationSet> {
    let mut errors = vec![];

    let mut tasks = tokio::task::JoinSet::new();

    for source in sources.iter() {
        let source = source.clone();
        tasks.spawn(async move { source.annotations().await });
    }

    let mut annotations = BTreeSet::default();
    while let Some(res) = tasks.join_next().await {
        match res.into_diagnostic() {
            Ok((local_annotations, local_errors)) => {
                annotations.extend(local_annotations.iter().cloned());
                errors.extend(local_errors.iter().cloned());
            }
            Err(err) => {
                errors.push(err);
            }
        }
    }

    if !errors.is_empty() {
        Err(errors.into())
    } else {
        Ok(Arc::new(annotations))
    }
}

pub async fn reference_map(set: AnnotationSet) -> Result<AnnotationReferenceMap> {
    let mut map = HashMap::new();
    for (id, anno) in set.iter().enumerate() {
        let target = anno.target()?;
        let section = anno.target_section();
        let entry: &mut Vec<_> = map.entry((target, section)).or_default();
        entry.push(AnnotationWithId {
            id,
            annotation: anno.clone(),
        });
    }
    let map = map
        .into_iter()
        .map(|(key, value)| (key, value.into()))
        .collect();
    Ok(Arc::new(map))
}

#[derive(Clone, Debug, PartialEq, PartialOrd, Eq, Ord, Hash)]
pub struct AnnotationWithId {
    pub id: usize,
    pub annotation: Arc<Annotation>,
}

impl ops::Deref for AnnotationWithId {
    type Target = Arc<Annotation>;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.annotation
    }
}

#[derive(Debug, PartialEq, PartialOrd, Eq, Ord, Hash)]
pub struct Annotation {
    pub source: Path,
    pub anno_line: usize,
    pub original_target: Slice,
    pub original_text: Slice,
    pub original_quote: Slice,
    pub anno: AnnotationType,
    pub target: String,
    pub quote: String,
    pub comment: String,
    pub manifest_dir: Path,
    pub level: AnnotationLevel,
    pub format: Format,
    pub tracking_issue: String,
    pub feature: String,
    pub tags: BTreeSet<String>,
    pub blob_link: Option<Arc<str>>,
    /// The evidence that a requirement needs, where the requirement itself says so
    pub required: Option<Required>,
}

impl Annotation {
    pub fn target(&self) -> Result<Arc<Target>> {
        Target::from_annotation(self).map(Arc::new)
    }

    pub fn target_path(&self) -> &str {
        self.target_parts().0
    }

    // The JSON file needs to index the specification
    // to the same path that the annotation targets will have
    pub fn resolve_target_path(&self) -> String {
        let target_path = self.target_path();
        match target_path.contains("://") {
            // A URL should not be changed.
            true => target_path.into(),
            // A file path needs to match
            false => String::from(
                self.resolve_file(std::path::Path::new(target_path))
                    .unwrap()
                    .to_str()
                    .unwrap(),
            ),
        }
    }

    pub fn target_section(&self) -> Option<Arc<str>> {
        self.target_parts().1.map(Arc::from)
    }

    fn target_parts(&self) -> (&str, Option<&str>) {
        self.target
            .split_once('#')
            .map_or((&self.target, None), |(path, section)| {
                (path, Some(section))
            })
    }

    pub fn resolve_file(&self, file: &std::path::Path) -> Result<PathBuf> {
        // If we have the right path, just return it
        if file.is_file() {
            return Ok(file.to_path_buf());
        }

        let mut manifest_dir = self.manifest_dir.clone();
        loop {
            if manifest_dir.join(file).is_file() {
                return Ok(manifest_dir.join(file).into());
            }

            if !manifest_dir.pop() {
                break;
            }
        }

        Err(error!("Could not resolve file {:?}", file))
    }

    pub fn quote_range(&self, contents: &str) -> Option<(Range<usize>, crate::text::find::Kind)> {
        crate::text::find(&self.quote, contents)
    }

    /// Returns the 1-based (start_line, end_line) range for this annotation.
    pub fn line_range(&self) -> (u64, u64) {
        let start_line = self.anno_line as u64;
        let text_lines = self.original_text.lines().count() as u64;
        let end_line = start_line + text_lines - 1;
        (start_line, end_line)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Eq, Ord, Hash)]
pub enum AnnotationType {
    Spec,
    Test,
    #[default]
    Citation,
    Exception,
    Todo,
    Implication,
}

impl fmt::Display for AnnotationType {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Spec => "SPEC",
            Self::Test => "TEST",
            Self::Citation => "CITATION",
            Self::Exception => "EXCEPTION",
            Self::Todo => "TODO",
            Self::Implication => "IMPLICATION",
        })
    }
}

impl FromStr for AnnotationType {
    type Err = Error;

    fn from_str(v: &str) -> Result<Self, Self::Err> {
        match v {
            "SPEC" | "spec" => Ok(Self::Spec),
            "TEST" | "test" => Ok(Self::Test),
            "IMPLEMENTATION" | "implementation" | "CITATION" | "citation" => Ok(Self::Citation),
            "EXCEPTION" | "exception" => Ok(Self::Exception),
            "TODO" | "todo" => Ok(Self::Todo),
            "IMPLICATION" | "implication" => Ok(Self::Implication),
            _ => Err(error!(
                "Invalid annotation type {:?}, expected one of {:?}",
                v,
                Self::NAMES
            )),
        }
    }
}

impl AnnotationType {
    /// The names of the types, as they are written in an annotation
    pub const NAMES: [&'static str; 6] = [
        "spec",
        "test",
        "implementation",
        "exception",
        "todo",
        "implication",
    ];
}

/// A more specific kind of annotation, written in place of the type it refines.
///
/// A kind never changes how coverage is computed: the annotation counts as its base type. It is
/// recorded as a tag of the annotation, which every report format already carries, so that a
/// report can tell the kinds apart.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Eq, Ord, Hash)]
pub enum AnnotationKind {
    /// A formal statement of the cited text, such as a definition or a clause of a contract,
    /// counted as an implementation.
    ///
    /// A statement says in logic what the cited text says in words. A proof of the statement is
    /// then evidence that the thing it is about meets the cited text.
    Statement,
    /// A machine-checked proof that the cited text holds, counted as a test.
    ///
    /// A proof covers every input, where a test covers the inputs that it runs.
    Proof,
    /// The cited text is taken on trust, counted as an exception.
    ///
    /// An assumption is a requirement on the surroundings of the code, such as its caller or
    /// the machine it runs on: the code relies on it and does nothing to establish it. Its
    /// reason says why it is trusted.
    Assumption,
}

impl AnnotationKind {
    pub const ALL: [Self; 3] = [Self::Statement, Self::Proof, Self::Assumption];

    /// The type that an annotation of this kind is counted as
    pub fn base(self) -> AnnotationType {
        match self {
            Self::Statement => AnnotationType::Citation,
            Self::Proof => AnnotationType::Test,
            Self::Assumption => AnnotationType::Exception,
        }
    }

    /// The name of the kind, as it is written in an annotation and recorded in its tags
    pub fn name(self) -> &'static str {
        match self {
            Self::Statement => "statement",
            Self::Proof => "proof",
            Self::Assumption => "assumption",
        }
    }

    /// The kind that the type and the tags of an annotation record
    pub fn of(annotation: &Annotation) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| annotation.anno == kind.base() && annotation.tags.contains(kind.name()))
    }
}

impl fmt::Display for AnnotationKind {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for AnnotationKind {
    type Err = Error;

    fn from_str(v: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| v == kind.name() || v == kind.name().to_ascii_uppercase())
            .ok_or_else(|| {
                error!(
                    "Invalid annotation kind {:?}, expected one of {:?}",
                    v,
                    Self::ALL.map(Self::name)
                )
            })
    }
}

/// Parses the `type` of an annotation in a comment.
///
/// The value names a type, or a kind, which stands for the type that it refines.
pub fn parse_type(v: &str) -> Result<(AnnotationType, Option<AnnotationKind>)> {
    if let Ok(kind) = v.parse::<AnnotationKind>() {
        return Ok((kind.base(), Some(kind)));
    }

    if let Ok(ty) = v.parse::<AnnotationType>() {
        return Ok((ty, None));
    }

    let mut expected = AnnotationType::NAMES.to_vec();
    expected.extend(AnnotationKind::ALL.map(AnnotationKind::name));
    Err(error!(
        "Invalid annotation type {:?}, expected one of {:?}",
        v, expected
    ))
}

/// A field of a `proof` that says what checked it.
///
/// A proof is evidence as far as its checker and the model that it is about can be trusted, and
/// two proofs of one text are independent evidence only where those differ. Each field is
/// written as `name` or `name@version`, and is recorded as the tag `field=value` of the
/// annotation, beside its kind.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Eq, Ord, Hash)]
pub enum ProofField {
    /// The program that checked the proof
    Checker,
    /// The model that the proof is about, such as the model of a machine or of a language
    Model,
}

impl ProofField {
    pub const ALL: [Self; 2] = [Self::Checker, Self::Model];

    /// The name of the field, as it is written in an annotation
    pub fn name(self) -> &'static str {
        match self {
            Self::Checker => "checker",
            Self::Model => "model",
        }
    }

    /// The tag that records `value` for the field
    pub fn tag(self, value: &str) -> String {
        format!("{}={value}", self.name())
    }

    /// The value of the field, where the annotation is a proof that has it
    pub fn of(self, annotation: &Annotation) -> Option<&str> {
        if AnnotationKind::of(annotation) != Some(AnnotationKind::Proof) {
            return None;
        }

        annotation
            .tags
            .iter()
            .find_map(|tag| tag.strip_prefix(self.name())?.strip_prefix('='))
    }

    /// Checks that `value` is a `name` or a `name@version`.
    ///
    /// The reports write the value inside a list, so it holds no space, comma or bracket.
    pub fn validate(self, value: &str) -> Result<()> {
        let is_valid = |part: &str| {
            !part.is_empty()
                && !part
                    .chars()
                    .any(|c| c.is_whitespace() || ",()[]=@".contains(c))
        };

        let (name, version) = match value.split_once('@') {
            Some((name, version)) => (name, Some(version)),
            None => (value, None),
        };

        if is_valid(name) && version.is_none_or(is_valid) {
            return Ok(());
        }

        Err(error!(
            "Invalid {} {:?}, expected `name` or `name@version`, without spaces, commas or brackets",
            self.name(),
            value
        ))
    }

    /// The name in a value of the field, without its version
    pub fn unversioned(value: &str) -> &str {
        value.split_once('@').map_or(value, |(name, _)| name)
    }
}

/// The checker that a `proof` names: the name in its `checker` field, without the version.
///
/// Two proofs are independent evidence only where their checkers differ. A name says which
/// checker it is whatever its case, so `my-checker@1.2.0`, `my-checker@2` and `My-Checker` are
/// one checker. It is written as the proof that was read first writes it.
#[derive(Clone, Copy, Debug)]
pub struct Checker<'a>(&'a str);

impl<'a> Checker<'a> {
    /// The checker that the value of a `checker` field names
    pub fn new(value: &'a str) -> Self {
        Self(ProofField::unversioned(value))
    }

    /// The checker of an annotation, where it is a proof that names one
    pub fn of(annotation: &'a Annotation) -> Option<Self> {
        ProofField::Checker.of(annotation).map(Self::new)
    }

    /// The name as it is compared
    fn folded(&self) -> impl Iterator<Item = char> + 'a {
        self.0.chars().flat_map(char::to_lowercase)
    }
}

impl PartialEq for Checker<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.folded().eq(other.folded())
    }
}

impl Eq for Checker<'_> {}

impl PartialOrd for Checker<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<core::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Checker<'_> {
    fn cmp(&self, other: &Self) -> core::cmp::Ordering {
        self.folded().cmp(other.folded())
    }
}

impl fmt::Display for Checker<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// What a citation is evidence of, under the name that the reports give it: the kind of the
/// annotation, or its type where it has no kind.
///
/// A project can say which of these a requirement needs, see [`Required`].
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, Eq, Ord, Hash)]
pub enum Evidence {
    Implementation,
    Statement,
    Implication,
    Test,
    Proof,
    Exception,
    Assumption,
}

impl Evidence {
    pub const ALL: [Self; 7] = [
        Self::Implementation,
        Self::Statement,
        Self::Implication,
        Self::Test,
        Self::Proof,
        Self::Exception,
        Self::Assumption,
    ];

    /// The name of the evidence, as the snapshot report writes it
    pub fn name(self) -> &'static str {
        match self {
            Self::Implementation => "implementation",
            Self::Statement => "statement",
            Self::Implication => "implication",
            Self::Test => "test",
            Self::Proof => "proof",
            Self::Exception => "exception",
            Self::Assumption => "assumption",
        }
    }

    /// The evidence that an annotation gives for the text that it cites.
    ///
    /// A requirement and a `todo` give none.
    pub fn of(annotation: &Annotation) -> Option<Self> {
        if let Some(kind) = AnnotationKind::of(annotation) {
            return Some(match kind {
                AnnotationKind::Statement => Self::Statement,
                AnnotationKind::Proof => Self::Proof,
                AnnotationKind::Assumption => Self::Assumption,
            });
        }

        match annotation.anno {
            AnnotationType::Citation => Some(Self::Implementation),
            AnnotationType::Implication => Some(Self::Implication),
            AnnotationType::Test => Some(Self::Test),
            AnnotationType::Exception => Some(Self::Exception),
            AnnotationType::Spec | AnnotationType::Todo => None,
        }
    }
}

impl fmt::Display for Evidence {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Evidence {
    type Err = Error;

    fn from_str(v: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|evidence| v == evidence.name())
            .ok_or_else(|| {
                error!(
                    "Invalid evidence {:?}, expected one of {:?}",
                    v,
                    Self::ALL.map(Self::name)
                )
            })
    }
}

/// One item in `require`: a kind, or a group where any one kind may cover the requirement.
#[derive(Clone, Debug)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[cfg_attr(test, schemars(untagged))]
pub enum EvidenceClause<T> {
    Kind(T),
    Any(#[cfg_attr(test, schemars(length(min = 1)))] Vec<T>),
}

// Dispatch by input shape before deserializing each kind. An unknown kind
// keeps the original kind enum's diagnostic, including its accepted names.
impl<'de, T: serde::Deserialize<'de>> serde::Deserialize<'de> for EvidenceClause<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{value::StrDeserializer, Error, SeqAccess, Visitor};
        struct ClauseVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: serde::Deserialize<'de>> Visitor<'de> for ClauseVisitor<T> {
            type Value = EvidenceClause<T>;
            fn expecting(&self, fmt: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt.write_str("an evidence kind or a nonempty list of alternative kinds")
            }
            fn visit_str<E: Error>(self, name: &str) -> Result<Self::Value, E> {
                T::deserialize(StrDeserializer::new(name)).map(EvidenceClause::Kind)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut kinds = Vec::new();
                while let Some(kind) = seq.next_element()? {
                    kinds.push(kind);
                }
                if kinds.is_empty() {
                    return Err(A::Error::custom(
                        "an evidence alternative must name at least one kind",
                    ));
                }
                Ok(EvidenceClause::Any(kinds))
            }
        }
        deserializer.deserialize_any(ClauseVisitor(std::marker::PhantomData))
    }
}

/// The evidence that a requirement needs.
///
/// A requirement counts as complete once something cites it and something tests it, whatever
/// their kinds. Where a project asks for more, each requirement names the evidence that has to
/// cover the whole of its text.
#[derive(Clone, Debug, Default, PartialEq, PartialOrd, Eq, Ord, Hash)]
pub struct Required {
    pub evidence: BTreeSet<Evidence>,
    pub alternatives: BTreeSet<BTreeSet<Evidence>>,
    /// The number of different checkers that each have to prove the whole of the requirement
    pub checkers: usize,
}

impl Required {
    pub fn add_clause<T>(
        &mut self,
        clause: EvidenceClause<T>,
        parse: impl Fn(T) -> Result<Evidence>,
    ) -> Result {
        match clause {
            EvidenceClause::Kind(kind) => {
                self.evidence.insert(parse(kind)?);
            }
            EvidenceClause::Any(kinds) => {
                let kinds: BTreeSet<_> = kinds.into_iter().map(parse).collect::<Result<_>>()?;
                self.alternatives.insert(kinds);
            }
        }
        Ok(())
    }

    /// Returns `true` if the requirement needs nothing more than the default
    pub fn is_empty(&self) -> bool {
        self.evidence.is_empty() && self.alternatives.is_empty() && self.checkers == 0
    }
}

// The order is in terms of priority from least to greatest
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd, Eq, Ord, Hash, Serialize)]
#[cfg_attr(test, derive(bolero::TypeGenerator))]
pub enum AnnotationLevel {
    #[default]
    Auto,
    May,
    Should,
    Must,
}

impl AnnotationLevel {
    pub const LEVELS: [Self; 4] = [Self::Auto, Self::May, Self::Should, Self::Must];
}

impl fmt::Display for AnnotationLevel {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Auto => "AUTO",
            Self::May => "MAY",
            Self::Should => "SHOULD",
            Self::Must => "MUST",
        })
    }
}

impl FromStr for AnnotationLevel {
    type Err = Error;

    fn from_str(v: &str) -> Result<Self, Self::Err> {
        match v {
            "AUTO" => Ok(Self::Auto),
            "MUST" => Ok(Self::Must),
            "SHOULD" => Ok(Self::Should),
            "MAY" => Ok(Self::May),
            _ => Err(error!(
                "Invalid annotation level {:?}, expected one of {:?}",
                v,
                ["AUTO", "MUST", "SHOULD", "MAY"]
            )),
        }
    }
}
