//! Supported negative/media combinations and their numeric treatment preparation.
use super::{LookAsset, LookOrigin, frontier, monochrome, spektrafilm};
use crate::{
    Error,
    project::{FilmAndPaper, MaterialIds},
};
use std::sync::atomic::AtomicBool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Negative {
    Colour(spektrafilm::Negative),
    Monochrome(monochrome::Negative),
}
impl Negative {
    pub fn all() -> impl Iterator<Item = Self> {
        spektrafilm::Negative::all()
            .map(Self::Colour)
            .chain(monochrome::Negative::all().map(Self::Monochrome))
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Colour(v) => v.name(),
            Self::Monochrome(v) => v.name(),
        }
    }
    pub fn default_paper(self) -> Paper {
        match self {
            Self::Colour(_) => Paper::Colour(Default::default()),
            Self::Monochrome(_) => Paper::Monochrome(Default::default()),
        }
    }
}
impl From<spektrafilm::Negative> for Negative {
    fn from(value: spektrafilm::Negative) -> Self {
        Self::Colour(value)
    }
}
impl From<monochrome::Negative> for Negative {
    fn from(value: monochrome::Negative) -> Self {
        Self::Monochrome(value)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Paper {
    Colour(spektrafilm::Paper),
    Monochrome(monochrome::Paper),
    Frontier(frontier::Variant),
}
impl Paper {
    pub fn all() -> impl Iterator<Item = Self> {
        spektrafilm::Paper::all()
            .map(Self::Colour)
            .chain(monochrome::Paper::all().map(Self::Monochrome))
            .chain(frontier::Variant::all().map(Self::Frontier))
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Colour(v) => v.name(),
            Self::Monochrome(v) => v.name(),
            Self::Frontier(v) => v.name(),
        }
    }
    /// Current provider support, not a judgment of photographic plausibility.
    pub fn supports_negative(self, negative: Negative) -> bool {
        Selection::new(Some(negative), self).is_some()
    }
}
impl From<spektrafilm::Paper> for Paper {
    fn from(value: spektrafilm::Paper) -> Self {
        Self::Colour(value)
    }
}
impl From<monochrome::Paper> for Paper {
    fn from(value: monochrome::Paper) -> Self {
        Self::Monochrome(value)
    }
}

/// Each provider owns only its supported formation/printing relationships.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Selection {
    Colour(spektrafilm::Selection),
    Monochrome(monochrome::Selection),
    Frontier(frontier::Selection),
}
impl From<spektrafilm::Selection> for Selection {
    fn from(value: spektrafilm::Selection) -> Self {
        Self::Colour(value)
    }
}
impl From<monochrome::Selection> for Selection {
    fn from(value: monochrome::Selection) -> Self {
        Self::Monochrome(value)
    }
}
impl Selection {
    pub fn new(negative: Option<Negative>, paper: Paper) -> Option<Self> {
        match (negative, paper) {
            (None, Paper::Frontier(variant)) => Some(Self::Frontier(frontier::Selection {
                negative: None,
                variant,
            })),
            (Some(Negative::Colour(negative)), Paper::Frontier(variant)) => {
                Some(Self::Frontier(frontier::Selection {
                    negative: Some(negative),
                    variant,
                }))
            }
            (Some(Negative::Monochrome(_)), Paper::Frontier(_)) => None,
            (None, Paper::Colour(paper)) => Some(
                spektrafilm::Selection {
                    negative: None,
                    paper,
                }
                .into(),
            ),
            (Some(Negative::Colour(negative)), Paper::Colour(paper)) => Some(
                spektrafilm::Selection {
                    negative: Some(negative),
                    paper,
                }
                .into(),
            ),
            (None, Paper::Monochrome(paper)) => Some(monochrome::Selection::from(paper).into()),
            (Some(Negative::Monochrome(negative)), Paper::Monochrome(paper)) => Some(
                monochrome::Selection {
                    negative: Some(negative),
                    paper,
                }
                .into(),
            ),
            _ => None,
        }
    }
    pub fn record(self) -> FilmAndPaper {
        let selection = match self {
            Self::Colour(s) => MaterialIds::Photochemical {
                negative: s.negative.map(|stock| stock.id().into()),
                paper: s.paper.id().into(),
            },
            Self::Monochrome(s) => MaterialIds::Photochemical {
                negative: s.negative.map(|stock| stock.id().into()),
                paper: s.paper.id().into(),
            },
            Self::Frontier(s) => MaterialIds::Renderer {
                negative: s.negative.map(|stock| stock.id().into()),
                renderer: s.variant.id().into(),
            },
        };
        FilmAndPaper {
            name: self.name(),
            selection,
        }
    }

    pub fn from_ids(ids: &MaterialIds) -> Option<Self> {
        match ids {
            MaterialIds::Photochemical { negative, paper } => {
                let negative = negative.as_deref();
                spektrafilm::Selection::from_ids(negative, paper)
                    .map(Self::Colour)
                    .or_else(|| {
                        monochrome::Selection::from_ids(negative, paper).map(Self::Monochrome)
                    })
            }
            MaterialIds::Renderer { negative, renderer } => {
                frontier::Selection::from_ids(negative.as_deref(), renderer).map(Self::Frontier)
            }
        }
    }

    pub fn from_origin(origin: &LookOrigin) -> Option<Self> {
        spektrafilm::Selection::from_origin(origin)
            .map(Self::Colour)
            .or_else(|| monochrome::Selection::from_origin(origin).map(Self::Monochrome))
            .or_else(|| frontier::Selection::from_origin(origin).map(Self::Frontier))
    }
    pub fn origin(self) -> LookOrigin {
        match self {
            Self::Colour(v) => v.origin(),
            Self::Monochrome(v) => v.origin(),
            Self::Frontier(v) => v.origin(),
        }
    }
    pub fn name(self) -> String {
        match self {
            Self::Colour(v) => v.name(),
            Self::Monochrome(v) => v.name(),
            Self::Frontier(v) => v.name(),
        }
    }
    pub fn negative(self) -> Option<Negative> {
        match self {
            Self::Colour(v) => v.negative.map(Negative::Colour),
            Self::Monochrome(v) => v.negative.map(Negative::Monochrome),
            Self::Frontier(v) => v.negative.map(Negative::Colour),
        }
    }
    pub fn paper(self) -> Paper {
        match self {
            Self::Colour(v) => Paper::Colour(v.paper),
            Self::Monochrome(v) => Paper::Monochrome(v.paper),
            Self::Frontier(v) => Paper::Frontier(v.variant),
        }
    }
    pub fn bake(self, size: u32, cancel: &AtomicBool) -> Result<LookAsset, Error> {
        match self {
            Self::Colour(v) => spektrafilm::Model::new(v, cancel)?.bake(size, cancel),
            Self::Monochrome(v) => monochrome::Model::new(v).bake(size, cancel),
            Self::Frontier(v) => frontier::Model::new(v, cancel)?.bake(size, cancel),
        }
    }
}

impl FilmAndPaper {
    pub fn resolve(&self) -> Result<Selection, Error> {
        Selection::from_ids(&self.selection).ok_or_else(|| {
            super::failure(format!(
                "Film & paper is not in this version’s catalogue: {}",
                self.name
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontier_supports_colour_stocks_and_none_but_not_monochrome_stocks() {
        for variant in frontier::Variant::all() {
            let paper = Paper::Frontier(variant);
            let none = Selection::new(None, paper).unwrap();
            assert_eq!(none.negative(), None);
            assert_eq!(none.paper(), paper);
            for stock in spektrafilm::Negative::all() {
                let negative = Negative::Colour(stock);
                let selection = Selection::new(Some(negative), paper).unwrap();
                assert!(paper.supports_negative(negative));
                assert_eq!(selection.negative(), Some(negative));
                assert_eq!(selection.paper(), paper);
                assert_eq!(Selection::from_origin(&selection.origin()), Some(selection));
            }
            for stock in monochrome::Negative::all() {
                assert!(!paper.supports_negative(Negative::Monochrome(stock)));
                assert!(Selection::new(Some(Negative::Monochrome(stock)), paper).is_none());
            }
        }
    }
}
