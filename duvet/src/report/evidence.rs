// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

//! Checks that each requirement has the evidence that the project asks of it.
//!
//! The snapshot report records the kinds of citation that a requirement has, and a change in
//! them shows in its diff. Nothing says which kinds a requirement needs: where a proof and a
//! test cite one requirement, the proof can be deleted and the requirement still counts as
//! tested. A project states what its requirements need with `[[evidence]]` entries in the
//! configuration, or with `require` on a requirement in a requirement file, and the report
//! fails where a requirement lacks one of them.

use super::{Reference, ReportResult, TargetReport};
use crate::{
    annotation::{Annotation, AnnotationLevel, AnnotationType, Checker, Evidence, Required},
    target::Target,
    Error, Result,
};
use duvet_core::{error, progress};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

/// How a target matches: as a `[[source]]` pattern does, where `*` and `?` stay within a
/// directory and `**` matches any number of directories
const MATCH_OPTIONS: glob::MatchOptions = glob::MatchOptions {
    case_sensitive: true,
    require_literal_separator: true,
    require_literal_leading_dot: false,
};

/// Says what the requirements of some specifications need
#[derive(Clone, Debug)]
pub struct Rule {
    /// The target, as the configuration writes it
    target: Option<Arc<str>>,
    /// Matches the path of a specification
    path: Option<glob::Pattern>,
    /// Matches the id of a section, where the target names one
    section: Option<glob::Pattern>,
    /// The level of the requirements that the rule applies to, where it names one
    level: Option<AnnotationLevel>,
    required: Required,
}

impl Rule {
    /// Creates a rule for the requirements of `target`, which is a pattern for the path of a
    /// specification with an optional `#section`, at `level`
    pub fn new(
        target: Option<&str>,
        level: Option<AnnotationLevel>,
        required: Required,
    ) -> Result<Self> {
        let pattern = |value: &str| {
            glob::Pattern::new(value)
                .map_err(|err| error!("invalid evidence target {:?}: {}", value, err))
        };

        let (path, section) = match target.map(|target| target.split_once('#')) {
            Some(Some((path, section))) => (Some(pattern(path)?), Some(pattern(section)?)),
            Some(None) => (target.map(pattern).transpose()?, None),
            None => (None, None),
        };

        Ok(Self {
            target: target.map(Arc::from),
            path,
            section,
            level,
            required,
        })
    }

    /// The entry, as the configuration writes it
    pub(crate) fn entry(&self) -> String {
        let mut entry = vec![];

        if let Some(target) = &self.target {
            entry.push(format!("target = {target:?}"));
        }

        if let Some(level) = self.level {
            entry.push(format!("level = \"{level}\""));
        }

        entry.join(", ")
    }

    fn matches(&self, target: &Target, requirement: &Annotation) -> bool {
        if self.level.is_some_and(|level| level != requirement.level) {
            return false;
        }

        if let Some(path) = &self.path {
            if !path.matches_with(&target.path.to_string(), MATCH_OPTIONS) {
                return false;
            }
        }

        if let Some(section) = &self.section {
            let id = requirement.target_section();
            if !id.is_some_and(|id| section.matches_with(&id, MATCH_OPTIONS)) {
                return false;
            }
        }

        true
    }
}

/// Describes the requirements that the rule applies to.
///
/// The alternate form puts the target on a line of its own.
impl fmt::Display for Rule {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.level {
            Some(level) => write!(f, "each {level} requirement")?,
            None => write!(f, "each requirement")?,
        }

        if let Some(target) = &self.target {
            let separator = if f.alternate() { '\n' } else { ' ' };
            write!(f, "{separator}of {target:?}")?;
        }

        Ok(())
    }
}

/// Reports an error for each requirement that lacks evidence that it needs
pub fn report(report: &ReportResult, rules: &[Rule]) -> Result {
    let is_required = |annotation: &Arc<Annotation>| annotation.required.is_some();

    // nothing asks anything of a requirement
    if rules.is_empty() && !report.annotations.iter().any(is_required) {
        return Ok(());
    }

    let progress = progress!("Checking evidence");

    let mut checked = Checked {
        matched: vec![false; rules.len()],
        ..Default::default()
    };
    let mut errors = vec![];
    for (target, report) in report.targets.iter() {
        check_target(target, report, rules, &mut checked, &mut errors);
    }

    // An entry that names a target and matches no requirement is a mistake, such as a
    // misspelled pattern: it would hold nothing to anything, and nothing would say so.
    for (rule, matched) in rules.iter().zip(&checked.matched) {
        if rule.target.is_some() && !matched {
            errors.push(error!(
                "`[[evidence]]` matches no requirement\n{}",
                rule.entry()
            ));
        }
    }

    if !errors.is_empty() {
        // Each error is printed by itself. As one of a set of errors it would be wrapped a
        // second time, which breaks the lines of a long requirement.
        for error in &errors {
            eprintln!("{error:?}");
        }

        return Err(error!(
            "encountered {} errors while checking evidence",
            errors.len()
        ));
    }

    let Checked { total, held, .. } = checked;
    if held == total {
        progress!(progress, "Checked evidence of {held} requirements");
    } else {
        progress!(
            progress,
            "Checked evidence of {held} of {total} requirements"
        );
    }

    Ok(())
}

/// What a check has seen so far
#[derive(Debug, Default)]
struct Checked {
    /// The requirements of the report
    total: usize,
    /// The requirements that need evidence
    held: usize,
    /// For each entry of the configuration, whether a requirement matches it
    matched: Vec<bool>,
}

/// Checks the requirements of one specification
fn check_target(
    target: &Target,
    report: &TargetReport,
    rules: &[Rule],
    checked: &mut Checked,
    errors: &mut Vec<Error>,
) {
    // the requirements of the specification, each with what it needs, if anything
    let mut requirements: BTreeMap<usize, Option<Requirement>> = BTreeMap::new();

    for reference in &report.references {
        let annotation: &Annotation = &reference.annotation;

        if annotation.anno != AnnotationType::Spec {
            continue;
        }

        if let Some(requirement) = requirements.get_mut(&reference.annotation.id) {
            if let Some(requirement) = requirement {
                requirement.references.push(reference);
            }
            continue;
        }

        // every entry of the configuration that matches is in use, and the last one applies
        let mut applies = None;
        for (rule, matched) in rules.iter().zip(checked.matched.iter_mut()) {
            if rule.matches(target, annotation) {
                *matched = true;
                applies = Some(rule);
            }
        }

        // what the requirement says of itself comes before what the configuration says
        let needs = match (annotation.required.as_ref(), applies) {
            (Some(required), _) => Some((required, None)),
            (None, Some(rule)) => Some((&rule.required, Some(rule))),
            (None, None) => None,
        };

        let requirement =
            needs
                .filter(|(required, _)| !required.is_empty())
                .map(|(required, rule)| Requirement {
                    target,
                    annotation,
                    required,
                    rule,
                    references: vec![reference],
                });

        requirements.insert(reference.annotation.id, requirement);
    }

    checked.total += requirements.len();

    let requirements: Vec<_> = requirements.into_values().flatten().collect();
    checked.held += requirements.len();

    if requirements.is_empty() {
        return;
    }

    // the evidence at each offset of the specification
    let mut coverage: BTreeMap<usize, Found> = BTreeMap::new();
    for reference in &report.references {
        let Some(evidence) = Evidence::of(&reference.annotation) else {
            continue;
        };

        // a checker counts once, whatever its version and the case of its name
        let checker = Checker::of(&reference.annotation);

        for offset in reference.start()..reference.end() {
            let found = coverage.entry(offset).or_default();
            found.insert(evidence);
            found.checkers.extend(checker);
        }
    }

    for requirement in &requirements {
        requirement.check(&coverage, errors);
    }
}

/// The evidence that is found at an offset of a specification
#[derive(Clone, Debug, Default)]
struct Found<'a> {
    evidence: u8,
    /// The checkers that the proofs at the offset name
    checkers: BTreeSet<Checker<'a>>,
}

impl Found<'_> {
    fn insert(&mut self, evidence: Evidence) {
        self.evidence |= 1 << evidence as u8;
    }

    fn contains(&self, evidence: Evidence) -> bool {
        self.evidence & (1 << evidence as u8) != 0
    }
}

/// A requirement that needs evidence
struct Requirement<'a> {
    target: &'a Target,
    annotation: &'a Annotation,
    required: &'a Required,
    /// The entry of the configuration that says what it needs, unless the requirement does
    rule: Option<&'a Rule>,
    /// The text of the requirement in its specification
    references: Vec<&'a Reference>,
}

impl Requirement<'_> {
    fn check(&self, coverage: &BTreeMap<usize, Found>, errors: &mut Vec<Error>) {
        // how much of the text of the requirement each evidence and each checker covers
        let mut len = 0;
        let mut covered = [0usize; Evidence::ALL.len()];
        let mut checked: BTreeMap<Checker, usize> = BTreeMap::new();

        for reference in &self.references {
            for offset in reference.start()..reference.end() {
                len += 1;

                let Some(found) = coverage.get(&offset) else {
                    continue;
                };

                for evidence in Evidence::ALL {
                    if found.contains(evidence) {
                        covered[evidence as usize] += 1;
                    }
                }

                for checker in found.checkers.iter().copied() {
                    *checked.entry(checker).or_default() += 1;
                }
            }
        }

        let mut missing = vec![];
        let mut partial = vec![];
        for evidence in self.required.evidence.iter().copied() {
            match covered[evidence as usize] {
                0 => missing.push(evidence),
                covered if covered < len => partial.push(evidence),
                _ => {}
            }
        }
        let alternatives: Vec<_> = self
            .required
            .alternatives
            .iter()
            .filter(|kinds| !kinds.iter().any(|kind| covered[*kind as usize] == len))
            .collect();

        // the checkers that prove the whole of the requirement
        let checkers: Vec<_> = checked
            .iter()
            .filter(|(_, covered)| **covered == len)
            .map(|(checker, _)| *checker)
            .collect();
        // a requirement that has no proof is reported as that
        let lacks_checkers =
            checkers.len() < self.required.checkers && !missing.contains(&Evidence::Proof);

        if missing.is_empty() && partial.is_empty() && alternatives.is_empty() && !lacks_checkers {
            return;
        }

        let found: Vec<_> = Evidence::ALL
            .into_iter()
            .filter(|evidence| covered[*evidence as usize] > 0)
            .collect();
        let has = if found.is_empty() {
            "has no citation".to_string()
        } else {
            format!("has {}", List(&found))
        };

        let help = match self.rule {
            Some(rule) => format!("required by `[[evidence]]` for {rule:#}"),
            None => "required by the requirement itself".to_string(),
        };

        let mut push = |error: Error, label: &str| {
            let error = error
                .with_source_slice(self.annotation.original_quote.clone(), label)
                .with_help(&help);
            errors.push(error);
        };

        // The first line names what is missing and the section. The path of the specification
        // is on a line of its own, since a long line is wrapped and may be split inside a name.
        let section = self.annotation.target_section().unwrap_or_default();
        let path = &self.target.path;

        for kinds in alternatives {
            let choices = kinds
                .iter()
                .map(|kind| format!("`{kind}`"))
                .collect::<Vec<_>>()
                .join(" or ");
            push(
                error!(
                    "missing full coverage by {} in section {:?}\nof {}",
                    choices, section, path
                ),
                &has,
            );
        }
        if !missing.is_empty() {
            let missing = List(&missing);
            push(
                error!("missing {} in section {:?}\nof {}", missing, section, path),
                &has,
            );
        }

        if !partial.is_empty() {
            // The text of a requirement includes the white space between its words, and the
            // snapshot report does not show a gap that is white space only. Name the text that
            // each kind does not cover, so that the gap between two citations can be found.
            let label = partial
                .iter()
                .map(|evidence| {
                    let uncovered = self.uncovered(coverage, *evidence);
                    let is_gap = uncovered.iter().all(|part| part.trim().is_empty());
                    let gap = if is_gap {
                        ", the white space between two citations"
                    } else {
                        ""
                    };
                    format!("no `{evidence}` covers {}{gap}", Parts(&uncovered))
                })
                .collect::<Vec<_>>()
                .join("; ");
            let partial = List(&partial);
            push(
                error!("partial {} in section {:?}\nof {}", partial, section, path),
                &label,
            );
        }

        if lacks_checkers {
            let required = self.required.checkers;
            let label = if checkers.is_empty() {
                "no checker is named for the whole of this".to_string()
            } else {
                format!("checked by {}", List(&checkers))
            };
            push(
                error!(
                    "missing `proof` by {} checkers in section {:?}\nof {}",
                    required, section, path
                ),
                &label,
            );
        }
    }

    /// The parts of the text of the requirement that `evidence` does not cover
    fn uncovered(&self, coverage: &BTreeMap<usize, Found>, evidence: Evidence) -> Vec<&str> {
        let mut parts = vec![];

        for reference in &self.references {
            let start = reference.start();
            let end = reference.end();
            // where the part that is being read starts
            let mut open = None;

            for offset in start..=end {
                let is_covered = offset == end
                    || coverage
                        .get(&offset)
                        .is_some_and(|found| found.contains(evidence));

                match (open, is_covered) {
                    (None, false) => open = Some(offset),
                    (Some(from), true) => {
                        parts.push(&reference.text[from - start..offset - start]);
                        open = None;
                    }
                    _ => {}
                }
            }
        }

        parts
    }
}

/// Writes parts of a text as a list in a sentence, each in quotes
struct Parts<'a>(&'a [&'a str]);

impl fmt::Display for Parts<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (idx, part) in self.0.iter().enumerate() {
            if idx > 0 {
                let is_last = idx + 1 == self.0.len();
                f.write_str(if is_last { " and " } else { ", " })?;
            }
            write!(f, "{part:?}")?;
        }
        Ok(())
    }
}

/// Writes names as a list in a sentence
struct List<'a, T>(&'a [T]);

impl<T: fmt::Display> fmt::Display for List<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (idx, name) in self.0.iter().enumerate() {
            if idx > 0 {
                let is_last = idx + 1 == self.0.len();
                f.write_str(if is_last { " and " } else { ", " })?;
            }
            write!(f, "`{name}`")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::specification::Format;
    use duvet_core::file::SourceFile;

    fn required(evidence: &[Evidence]) -> Required {
        Required {
            evidence: evidence.iter().copied().collect(),
            ..Default::default()
        }
    }

    fn rule(target: Option<&str>, level: Option<AnnotationLevel>) -> Rule {
        Rule::new(target, level, required(&[Evidence::Proof])).unwrap()
    }

    fn target(path: &str) -> Target {
        path.parse().unwrap()
    }

    /// A requirement that names `target` at `level`
    fn requirement(target: &str, level: AnnotationLevel) -> Annotation {
        let contents = format!("target = {target:?}\n");
        let source = SourceFile::new("requirement.toml", contents.as_str()).unwrap();
        let text = source.substr_range(0..contents.len()).unwrap();
        Annotation {
            source: source.path().clone(),
            anno_line: 1,
            original_target: text.clone(),
            original_text: text.clone(),
            original_quote: text,
            anno: AnnotationType::Spec,
            target: target.to_string(),
            quote: String::new(),
            comment: String::new(),
            manifest_dir: source.path().clone(),
            level,
            format: Format::Auto,
            tracking_issue: String::new(),
            feature: String::new(),
            tags: Default::default(),
            blob_link: None,
            required: None,
        }
    }

    #[test]
    fn rule_without_target_matches_everything() {
        let rule = rule(None, None);
        let must = requirement("spec.md#section", AnnotationLevel::Must);
        let auto = requirement("https://example.com/spec.txt#a", AnnotationLevel::Auto);
        assert!(rule.matches(&target("spec.md"), &must));
        assert!(rule.matches(&target("https://example.com/spec.txt"), &auto));
    }

    #[test]
    fn rule_matches_level() {
        let rule = rule(None, Some(AnnotationLevel::Must));
        let must = requirement("spec.md#section", AnnotationLevel::Must);
        let should = requirement("spec.md#section", AnnotationLevel::Should);
        assert!(rule.matches(&target("spec.md"), &must));
        assert!(!rule.matches(&target("spec.md"), &should));
    }

    #[test]
    fn rule_matches_path_pattern() {
        let must = requirement("specs/a/result.md#section", AnnotationLevel::Must);

        for pattern in ["specs/a/result.md", "specs/*/result.md", "specs/**/*.md"] {
            let rule = rule(Some(pattern), None);
            assert!(
                rule.matches(&target("specs/a/result.md"), &must),
                "{pattern}"
            );
        }

        for pattern in ["specs/a/result", "specs/b/*.md", "result.md"] {
            let rule = rule(Some(pattern), None);
            assert!(
                !rule.matches(&target("specs/a/result.md"), &must),
                "{pattern}"
            );
        }
    }

    /// `*` stays within a directory and `**` does not, as in a `[[source]]` pattern
    #[test]
    fn rule_star_stops_at_a_separator() {
        let must = requirement("specs/a/b/result.md#section", AnnotationLevel::Must);
        let spec = target("specs/a/b/result.md");

        for pattern in ["specs/*/*/result.md", "specs/**/result.md", "**/*.md"] {
            assert!(rule(Some(pattern), None).matches(&spec, &must), "{pattern}");
        }

        for pattern in ["specs/*/result.md", "specs/*.md", "*.md", "specs/*"] {
            assert!(
                !rule(Some(pattern), None).matches(&spec, &must),
                "{pattern}"
            );
        }
    }

    #[test]
    fn rule_matches_url() {
        let must = requirement("https://example.com/spec.txt#a", AnnotationLevel::Must);
        let spec = target("https://example.com/spec.txt");
        assert!(rule(Some("https://example.com/spec.txt"), None).matches(&spec, &must));
        assert!(rule(Some("https://example.com/*"), None).matches(&spec, &must));
        assert!(!rule(Some("https://example.com/other.txt"), None).matches(&spec, &must));
    }

    #[test]
    fn rule_matches_section() {
        let must = requirement("spec.md#section-1", AnnotationLevel::Must);
        let spec = target("spec.md");
        assert!(rule(Some("spec.md#section-1"), None).matches(&spec, &must));
        assert!(rule(Some("spec.md#section-*"), None).matches(&spec, &must));
        assert!(!rule(Some("spec.md#section-2"), None).matches(&spec, &must));
        assert!(!rule(Some("other.md#section-1"), None).matches(&spec, &must));
    }

    #[test]
    fn invalid_pattern_is_an_error() {
        let error = Rule::new(Some("spec/***/a.md"), None, Default::default()).unwrap_err();
        assert!(
            error.to_string().contains("invalid evidence target"),
            "{error}"
        );
    }

    #[test]
    fn rule_writes_its_entry() {
        assert_eq!(rule(None, None).entry(), "");
        assert_eq!(
            rule(Some("spec.md#section"), Some(AnnotationLevel::Must)).entry(),
            "target = \"spec.md#section\", level = \"MUST\""
        );
    }

    #[test]
    fn rule_describes_its_requirements() {
        assert_eq!(rule(None, None).to_string(), "each requirement");
        assert_eq!(
            rule(Some("spec.md"), Some(AnnotationLevel::Must)).to_string(),
            "each MUST requirement of \"spec.md\""
        );
    }

    #[test]
    fn list_reads_as_a_sentence() {
        use Evidence::*;
        assert_eq!(List(&[Proof]).to_string(), "`proof`");
        assert_eq!(
            List(&[Statement, Proof]).to_string(),
            "`statement` and `proof`"
        );
        assert_eq!(
            List(&[Implementation, Statement, Proof]).to_string(),
            "`implementation`, `statement` and `proof`"
        );
    }

    /// A checker is its name, whatever its version and the case of the name
    #[test]
    fn checker_is_its_name() {
        let checker = Checker::new("my-checker@1.2.0");
        assert_eq!(checker, Checker::new("my-checker@2"));
        assert_eq!(checker, Checker::new("My-Checker"));
        assert_ne!(checker, Checker::new("my-checker2"));
        assert_ne!(checker, Checker::new("my"));

        // a checker counts once, and is written as it was read first
        let mut checkers = BTreeSet::new();
        for value in ["My-Checker@1", "my-checker@2", "MY-CHECKER"] {
            checkers.insert(Checker::new(value));
        }
        let checkers: Vec<_> = checkers.into_iter().collect();
        assert_eq!(List(&checkers).to_string(), "`My-Checker`");
    }

    #[test]
    fn parts_read_as_a_sentence() {
        assert_eq!(Parts(&[" "]).to_string(), "\" \"");
        assert_eq!(
            Parts(&["The function", " ", "zero."]).to_string(),
            "\"The function\", \" \" and \"zero.\""
        );
    }

    /// Two citations that quote the two halves of a requirement leave out the space between
    /// them, which is part of its text
    #[test]
    fn uncovered_names_the_gap_between_two_citations() {
        let contents = "The function MUST return zero.";
        let source = SourceFile::new("spec.md", contents).unwrap();
        let target = Arc::new(target("spec.md"));
        let annotation = Arc::new(requirement("spec.md#result", AnnotationLevel::Must));
        let reference = Reference {
            target: target.clone(),
            annotation: crate::annotation::AnnotationWithId { id: 0, annotation },
            text: source.substr_range(0..contents.len()).unwrap(),
        };
        let required = required(&[Evidence::Proof]);
        let requirement = Requirement {
            target: &target,
            annotation: &reference.annotation,
            required: &required,
            rule: None,
            references: vec![&reference],
        };

        let cover = |ranges: &[(usize, usize)], evidence| {
            let mut coverage: BTreeMap<usize, Found> = BTreeMap::new();
            for offset in ranges.iter().flat_map(|(start, end)| *start..*end) {
                coverage.entry(offset).or_default().insert(evidence);
            }
            coverage
        };

        // "The function MUST" and "return zero."
        let halves = cover(&[(0, 17), (18, 30)], Evidence::Proof);
        assert_eq!(requirement.uncovered(&halves, Evidence::Proof), [" "]);
        // a test is not a proof
        assert_eq!(requirement.uncovered(&halves, Evidence::Test), [contents]);

        let overlapping = cover(&[(0, 18), (17, 30)], Evidence::Proof);
        assert!(requirement
            .uncovered(&overlapping, Evidence::Proof)
            .is_empty());

        let middle = cover(&[(4, 12)], Evidence::Proof);
        assert_eq!(
            requirement.uncovered(&middle, Evidence::Proof),
            ["The ", " MUST return zero."]
        );

        // the error names the part that lacks the proof
        let mut errors = vec![];
        requirement.check(&halves, &mut errors);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].to_string().starts_with("partial `proof`"));
        let labels: Vec<_> = miette::Diagnostic::labels(&errors[0])
            .into_iter()
            .flatten()
            .filter_map(|label| label.label().map(String::from))
            .collect();
        assert_eq!(
            labels,
            ["no `proof` covers \" \", the white space between two citations"]
        );
    }

    #[test]
    fn found_holds_each_evidence() {
        for evidence in Evidence::ALL {
            let mut found = Found::default();
            assert!(!found.contains(evidence));
            found.insert(evidence);
            for other in Evidence::ALL {
                assert_eq!(found.contains(other), other == evidence);
            }
        }
    }

    #[test]
    fn alternatives_require_full_coverage_by_one_kind() {
        use Evidence::{Implementation, Proof, Test};
        let contents = "The output MUST match.";
        let source = SourceFile::new("spec.md", contents).unwrap();
        let target = Arc::new(target("spec.md"));
        let annotation = Arc::new(requirement("spec.md#result", AnnotationLevel::Must));
        let reference = Reference {
            target: target.clone(),
            annotation: crate::annotation::AnnotationWithId { id: 0, annotation },
            text: source.substr_range(0..contents.len()).unwrap(),
        };
        let mut needed = required(&[Implementation]);
        needed
            .alternatives
            .insert([Test, Proof].into_iter().collect());
        let requirement = Requirement {
            target: &target,
            annotation: &reference.annotation,
            required: &needed,
            rule: None,
            references: vec![&reference],
        };
        let check = |implemented, test_end, proof_start| {
            let mut coverage = BTreeMap::new();
            for offset in 0..contents.len() {
                let mut found = Found::default();
                if implemented {
                    found.insert(Implementation);
                }
                if offset < test_end {
                    found.insert(Test);
                }
                if offset >= proof_start {
                    found.insert(Proof);
                }
                coverage.insert(offset, found);
            }
            let mut errors = vec![];
            requirement.check(&coverage, &mut errors);
            errors
                .into_iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
        };
        let end = contents.len();
        assert!(check(true, end, end).is_empty());
        assert!(check(true, 0, 0).is_empty());
        assert!(check(false, end, 0)[0].contains("missing `implementation`"));
        for errors in [check(true, 0, end), check(true, 6, 6)] {
            assert_eq!(errors.len(), 1);
            assert!(errors[0].contains("missing full coverage by `test` or `proof`"));
        }
    }
}
