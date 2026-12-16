//! Reproduction settings retain catalogue IDs even when the current catalogue
//! cannot resolve them into a renderable selection.
use super::{LutAsset, frontier, monochrome, spektrafilm};
use crate::Error;
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "process", rename_all = "snake_case", deny_unknown_fields)]
pub enum Reproduction {
    ColourPrint {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        negative: Option<String>,
        paper: String,
    },
    BlackAndWhitePrint {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        negative: Option<String>,
        paper: String,
    },
    /// Without a negative, use the scanner model's positive-input path.
    Frontier {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        negative: Option<String>,
        variant: String,
    },
}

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
    fn catalogue_ids(&self) -> impl Iterator<Item = &String> {
        let (negative, medium) = match self {
            Self::ColourPrint { negative, paper }
            | Self::BlackAndWhitePrint { negative, paper } => (negative, paper),
            Self::Frontier { negative, variant } => (negative, variant),
        };
        negative.iter().chain(std::iter::once(medium))
    }

    pub(crate) fn validate(&self) -> Result<(), &'static str> {
        if self.catalogue_ids().all(|id| super::valid_material_id(id)) {
            Ok(())
        } else {
            Err("invalid reproduction catalogue ID")
        }
    }

    pub(super) fn retained_bytes(&self) -> usize {
        self.catalogue_ids().map(String::capacity).sum()
    }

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
