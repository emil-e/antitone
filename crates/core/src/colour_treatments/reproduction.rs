//! Resolved reproduction settings. Each process owns its valid parameter types.
use super::{LutAsset, frontier, monochrome, spektrafilm};
use crate::{Error, project::Reproduction};
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    ColourPrint(spektrafilm::Selection),
    BlackAndWhitePrint(monochrome::Selection),
    Frontier(frontier::Selection),
}

impl From<spektrafilm::Selection> for Selection {
    fn from(value: spektrafilm::Selection) -> Self {
        Self::ColourPrint(value)
    }
}

impl From<monochrome::Selection> for Selection {
    fn from(value: monochrome::Selection) -> Self {
        Self::BlackAndWhitePrint(value)
    }
}

impl From<frontier::Selection> for Selection {
    fn from(value: frontier::Selection) -> Self {
        Self::Frontier(value)
    }
}

impl Selection {
    pub fn record(self) -> Reproduction {
        match self {
            Self::ColourPrint(s) => Reproduction::ColourPrint {
                negative: s.negative.map(|stock| stock.id().into()),
                paper: s.paper.id().into(),
            },
            Self::BlackAndWhitePrint(s) => Reproduction::BlackAndWhitePrint {
                negative: s.negative.map(|stock| stock.id().into()),
                paper: s.paper.id().into(),
            },
            Self::Frontier(s) => Reproduction::Frontier {
                negative: s.negative.map(|stock| stock.id().into()),
                variant: s.variant.id().into(),
            },
        }
    }

    pub fn name(self) -> String {
        match self {
            Self::ColourPrint(s) => s.name(),
            Self::BlackAndWhitePrint(s) => s.name(),
            Self::Frontier(s) => s.name(),
        }
    }

    pub fn bake(self, size: u32, cancel: &AtomicBool) -> Result<LutAsset, Error> {
        match self {
            Self::ColourPrint(s) => spektrafilm::Model::new(s, cancel)?.bake(size, cancel),
            Self::BlackAndWhitePrint(s) => monochrome::Model::new(s).bake(size, cancel),
            Self::Frontier(s) => frontier::Model::new(s, cancel)?.bake(size, cancel),
        }
    }
}

impl Reproduction {
    pub fn resolve(&self) -> Result<Selection, Error> {
        match self {
            Self::ColourPrint { negative, paper } => {
                spektrafilm::Selection::from_ids(negative.as_deref(), paper)
                    .map(Selection::ColourPrint)
            }
            Self::BlackAndWhitePrint { negative, paper } => {
                monochrome::Selection::from_ids(negative.as_deref(), paper)
                    .map(Selection::BlackAndWhitePrint)
            }
            Self::Frontier { negative, variant } => {
                frontier::Selection::from_ids(negative.as_deref(), variant).map(Selection::Frontier)
            }
        }
    }
}

pub(super) fn unavailable(kind: &str, id: &str) -> Error {
    super::failure(format!("This catalogue does not include {kind} “{id}”."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontier_resolves_each_variant_with_and_without_colour_stock() {
        for variant in frontier::Variant::all() {
            for negative in std::iter::once(None).chain(spektrafilm::Negative::all().map(Some)) {
                let selection = Selection::Frontier(frontier::Selection { negative, variant });
                assert_eq!(selection.record().resolve().unwrap(), selection);
            }
        }
    }

    #[test]
    fn resolution_never_switches_process_to_match_an_id() {
        let colour = spektrafilm::Negative::all().next().unwrap().id();
        let mono = monochrome::Negative::all().next().unwrap().id();
        for record in [
            Reproduction::ColourPrint {
                negative: None,
                paper: monochrome::Paper::default().id().into(),
            },
            Reproduction::BlackAndWhitePrint {
                negative: Some(colour.into()),
                paper: monochrome::Paper::default().id().into(),
            },
            Reproduction::Frontier {
                negative: Some(mono.into()),
                variant: frontier::Variant::Standard.id().into(),
            },
        ] {
            assert!(record.resolve().is_err());
        }
    }
}
