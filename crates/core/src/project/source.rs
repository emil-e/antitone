use super::{Result, require};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The photographic input, before the photo's orientation, framing and edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Source {
    Capture(Capture),
    Rgb { inputs: Box<[Source; 3]> },
}

impl Source {
    pub fn capture(path: PathBuf) -> Self {
        Self::Capture(Capture {
            path,
            starting_ev: None,
        })
    }

    pub fn file_name(&self) -> Option<&std::ffi::OsStr> {
        self.first_capture().path.file_name()
    }

    /// The first capture in source order, used as the representative locator.
    pub fn first_capture(&self) -> &Capture {
        match self {
            Self::Capture(capture) => capture,
            Self::Rgb { inputs } => inputs[0].first_capture(),
        }
    }

    /// The resolved Digital baseline; RGB sources always use the digital zero baseline.
    pub fn starting_ev(&self) -> Option<f64> {
        match self {
            Self::Capture(capture) => capture.starting_ev,
            Self::Rgb { .. } => Some(0.),
        }
    }

    /// Remove and return a capture's resolved Digital baseline. RGB baselines are implicit.
    pub fn take_starting_ev(&mut self) -> Option<f64> {
        match self {
            Self::Capture(capture) => capture.starting_ev.take(),
            Self::Rgb { .. } => None,
        }
    }

    /// Set a capture's resolved Digital baseline. RGB baselines are implicit and unchanged.
    pub fn set_starting_ev(&mut self, starting_ev: Option<f64>) {
        if let Self::Capture(capture) = self {
            capture.starting_ev = starting_ev;
        }
    }

    pub(super) fn validate(&self) -> Result<()> {
        for capture in self.captures() {
            require(!capture.path.as_os_str().is_empty(), "empty capture path")?;
        }
        Ok(())
    }

    pub fn captures(&self) -> impl Iterator<Item = &Capture> {
        match self {
            Self::Capture(capture) => {
                Box::new(std::iter::once(capture)) as Box<dyn Iterator<Item = &Capture> + '_>
            }
            Self::Rgb { inputs } => Box::new(inputs.iter().flat_map(Self::captures)),
        }
    }

    pub fn captures_mut(&mut self) -> impl Iterator<Item = &mut Capture> {
        match self {
            Self::Capture(capture) => {
                Box::new(std::iter::once(capture)) as Box<dyn Iterator<Item = &mut Capture> + '_>
            }
            Self::Rgb { inputs } => Box::new(inputs.iter_mut().flat_map(Self::captures_mut)),
        }
    }
}

/// A reference to a RAW file, resolved relative to its project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub path: PathBuf,
    /// Resolved Digital brightness baseline. Zero is distinct from an unresolved baseline.
    #[serde(default, skip_serializing_if = "starting_ev_is_missing")]
    pub starting_ev: Option<f64>,
}

fn starting_ev_is_missing(ev: &Option<f64>) -> bool {
    !ev.is_some_and(f64::is_finite)
}

impl Capture {
    pub fn resolve(&self, project_path: Option<&Path>) -> PathBuf {
        match project_path.and_then(Path::parent) {
            Some(parent) if self.path.is_relative() => parent.join(&self.path),
            _ => self.path.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(inputs: [Source; 3]) -> Source {
        Source::Rgb {
            inputs: Box::new(inputs),
        }
    }

    #[test]
    fn rgb_sources_serialize_as_strict_ordered_recursive_inputs() {
        let source = rgb([
            Source::capture("red.raw".into()),
            rgb([
                Source::capture("green-a.raw".into()),
                Source::capture("green-b.raw".into()),
                Source::capture("green-c.raw".into()),
            ]),
            Source::capture("blue.raw".into()),
        ]);
        let value = serde_json::to_value(&source).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "kind": "rgb",
                "inputs": [
                    {"kind": "capture", "path": "red.raw"},
                    {"kind": "rgb", "inputs": [
                        {"kind": "capture", "path": "green-a.raw"},
                        {"kind": "capture", "path": "green-b.raw"},
                        {"kind": "capture", "path": "green-c.raw"}
                    ]},
                    {"kind": "capture", "path": "blue.raw"}
                ]
            })
        );
        assert_eq!(serde_json::from_value::<Source>(value).unwrap(), source);
    }

    #[test]
    fn rgb_sources_reject_malformed_or_unknown_fields_at_every_level() {
        for value in [
            serde_json::json!({"kind":"rgb", "inputs": []}),
            serde_json::json!({"kind":"rgb", "inputs": [{"kind":"capture","path":"a"}]}),
            serde_json::json!({"kind":"rgb", "inputs": [
                {"kind":"capture","path":"a"},
                {"kind":"capture","path":"b"},
                {"kind":"capture","path":"c"},
                {"kind":"capture","path":"d"}
            ]}),
            serde_json::json!({"kind":"rgb", "inputs": [
                {"kind":"capture","path":"a","other":1},
                {"kind":"capture","path":"b"},
                {"kind":"capture","path":"c"}
            ]}),
            serde_json::json!({"kind":"rgb", "inputs": [], "other":1}),
        ] {
            assert!(serde_json::from_value::<Source>(value).is_err());
        }
    }

    #[test]
    fn nested_rgb_sources_validate_every_capture_path() {
        let source = rgb([
            Source::capture("first.raw".into()),
            rgb([
                Source::capture("second.raw".into()),
                Source::capture(PathBuf::new()),
                Source::capture("fourth.raw".into()),
            ]),
            Source::capture("fifth.raw".into()),
        ]);
        assert!(source.validate().is_err());
    }

    #[test]
    fn rgb_capture_traversal_and_exposure_mutations_follow_source_order() {
        let mut source = rgb([
            Source::capture("first.raw".into()),
            rgb([
                Source::capture("second.raw".into()),
                Source::capture("third.raw".into()),
                Source::capture("fourth.raw".into()),
            ]),
            Source::capture("fifth.raw".into()),
        ]);
        assert_eq!(source.file_name(), Some(std::ffi::OsStr::new("first.raw")));
        assert_eq!(
            source
                .captures()
                .map(|capture| capture.path.as_path())
                .collect::<Vec<_>>(),
            [
                "first.raw",
                "second.raw",
                "third.raw",
                "fourth.raw",
                "fifth.raw"
            ]
            .map(Path::new)
        );
        source.set_starting_ev(Some(8.));
        assert_eq!(source.starting_ev(), Some(0.));
        assert_eq!(source.take_starting_ev(), None);
        assert_eq!(source.starting_ev(), Some(0.));

        for (index, capture) in source.captures_mut().enumerate() {
            capture.starting_ev = Some(index as f64);
        }
        assert_eq!(
            source
                .captures()
                .map(|capture| capture.starting_ev)
                .collect::<Vec<_>>(),
            [Some(0.), Some(1.), Some(2.), Some(3.), Some(4.)]
        );
    }
}
