// Copyright Amazon.com, Inc. or its affiliates. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0

use crate::{
    annotation::{AnnotationSet, AnnotationType},
    comment::{self, QuoteMode},
    Error,
};
use duvet_core::path::Path;
use std::sync::Arc;

pub mod toml;

#[derive(Clone, Debug, PartialEq, PartialOrd, Ord, Eq, Hash)]
pub enum SourceFile {
    Text {
        pattern: comment::Pattern,
        default_type: AnnotationType,
        path: Path,
        blob_link: Option<Arc<str>>,
    },
    Toml(Path),
}

impl SourceFile {
    pub(crate) async fn annotations(&self, quotes: QuoteMode) -> (AnnotationSet, Vec<Error>) {
        match self {
            Self::Text {
                pattern,
                default_type,
                path,
                blob_link,
            } => match duvet_core::vfs::read_string(path).await {
                Ok(text) => {
                    comment::extract(&text, pattern, *default_type, blob_link.clone(), quotes)
                }
                Err(err) => (Default::default(), vec![err]),
            },
            Self::Toml(file) => toml::load(file).await,
        }
    }
}
