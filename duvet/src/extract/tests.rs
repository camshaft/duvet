// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use super::*;

macro_rules! snapshot_test {
    ($name:ident) => {
        snapshot_test!($name, ".txt");
    };
    ($name:ident, $ext:expr) => {
        #[test]
        fn $name() {
            let contents = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../specs/",
                stringify!($name),
                $ext,
            ));
            let path = concat!(stringify!($name), $ext);
            let contents = duvet_core::file::SourceFile::new(path, contents).unwrap();

            let spec = Format::Auto.parse(&contents).unwrap();
            let sections = extract_sections(&spec);

            let results: Vec<_> = sections
                .iter()
                .flat_map(|(section, features)| {
                    let id = &*section.id;
                    features.iter().map(move |feature| (id, feature))
                })
                .collect();

            insta::assert_debug_snapshot!(stringify!($name), results);
        }
    };
}

snapshot_test!(rfc9000);
snapshot_test!(rfc9001);
snapshot_test!(rfc9114);
snapshot_test!(esdk_client, ".md");
snapshot_test!(esdk_decrypt, ".md");
snapshot_test!(esdk_encrypt, ".md");
snapshot_test!(esdk_streaming, ".md");

/// The section `result` of a specification with the given text
fn result_section(text: &str) -> Specification {
    let contents = format!("# My spec\n\n## Result\n\n{text}\n");
    let contents = duvet_core::file::SourceFile::new("my-spec.md", contents.as_str()).unwrap();
    Format::Auto.parse(&contents).unwrap()
}

/// Writes the requirement file of the section `result`, after `existing` if there is one
async fn write_result(spec: &Specification, existing: Option<&str>) -> Result<String> {
    let sections = extract_sections(spec);
    let (section, features) = &sections[0];
    assert_eq!(&*section.id, "result");

    let kept = match existing {
        Some(existing) => {
            let file = duvet_core::file::SourceFile::new("result.toml", existing).unwrap();
            Kept::parse(&file, features).await?
        }
        None => Kept::default(),
    };

    let mut out = vec![];
    write_toml(
        &mut out,
        &"my-spec.md".parse().unwrap(),
        section,
        features,
        &kept,
    )?;
    Ok(String::from_utf8(out).unwrap())
}

/// Extraction writes a requirement file again each time it runs. What a requirement asks for
/// with `require` is written by hand, and is kept for the requirement that has the same text.
#[tokio::test]
async fn require_is_kept_test() {
    let spec = result_section("The function MUST return zero.\nIt SHOULD be fast.");

    let first = write_result(&spec, None).await.unwrap();
    assert_eq!(first.matches("[[spec]]").count(), 2);
    assert!(!first.contains("require"), "{first}");

    // one is added after the quote of the first requirement, one at the end of the file
    let edited = first.replacen(
        "'''\n\n",
        "'''\nrequire = [\"statement\", \"proof\"]\n\n",
        1,
    ) + "require = []\n";

    let second = write_result(&spec, Some(&edited)).await.unwrap();
    let expected = first
        .replacen(
            "'''\n\n",
            "'''\nrequire = [\"statement\", \"proof\"]\n\n",
            1,
        )
        .replacen("fast.\n'''\n", "fast.\n'''\nrequire = []\n", 1);
    assert_eq!(second, expected);

    // writing the file again changes nothing
    let third = write_result(&spec, Some(&second)).await.unwrap();
    assert_eq!(third, second);
}

/// A `require` whose requirement is no longer in the section is not dropped: extraction fails
#[tokio::test]
async fn require_of_a_removed_requirement_test() {
    let spec = result_section("The function MUST return zero.");
    let first = write_result(&spec, None).await.unwrap();
    let edited = first + "require = [\"proof\"]\n";

    let changed = result_section("The function MUST return one.");
    let error = write_result(&changed, Some(&edited)).await.unwrap_err();
    assert!(
        error.to_string().contains("would erase `require`"),
        "{error}"
    );

    // an entry that asks for nothing is replaced, as it was before
    let replaced = write_result(&changed, Some(&write_result(&spec, None).await.unwrap()))
        .await
        .unwrap();
    assert!(replaced.contains("return one."), "{replaced}");
    assert!(!replaced.contains("return zero."), "{replaced}");
}

/// `checkers` is kept as `require` is
#[tokio::test]
async fn checkers_is_kept_test() {
    let spec = result_section("The function MUST return zero.");
    let first = write_result(&spec, None).await.unwrap();

    // the two are written by hand at the end of the file, in the other order
    let edited = first.clone() + "checkers = 2\nrequire = [\"proof\"]\n";

    let second = write_result(&spec, Some(&edited)).await.unwrap();
    let expected = first.replacen("'''\n\n", "'''\nrequire = [\"proof\"]\ncheckers = 2\n\n", 1);
    assert_eq!(second, expected);

    let changed = result_section("The function MUST return one.");
    let error = write_result(&changed, Some(&second)).await.unwrap_err();
    assert!(
        error
            .to_string()
            .contains("would erase `require` and `checkers`"),
        "{error}"
    );
}
