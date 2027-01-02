//! Source topology with one payload per physical capture. Mapping retains both
//! the grouping and the illumination order through inspection and acquisition.
use crate::Error;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "project",
    serde(rename_all = "snake_case", deny_unknown_fields)
)]
pub enum Inputs<T> {
    Capture(T),
    Rgb(Box<[Self; 3]>),
}

impl<T> Inputs<T> {
    #[cfg(all(
        feature = "gpu",
        any(feature = "raw", all(test, feature = "render", feature = "project"))
    ))]
    pub(crate) fn source_gain(&self) -> f64 {
        match self {
            Self::Capture(_) => crate::capture::MAX_SOURCE_GAIN,
            Self::Rgb(inputs) => 3. * inputs.iter().map(Self::source_gain).fold(1., f64::max),
        }
    }

    pub(super) fn require_frame(&self, area: impl Fn(&T) -> [u32; 4]) -> Result<(), Error> {
        if let Self::Rgb(_) = self {
            let frame = area(self.first());
            if self.leaves().any(|capture| area(capture) != frame) {
                return Err(Error::Raw(
                    "RGB exposures must have the same developed frame".into(),
                ));
            }
        }
        Ok(())
    }

    pub(super) fn single(&self) -> Option<&T> {
        match self {
            Self::Capture(value) => Some(value),
            Self::Rgb(_) => None,
        }
    }

    pub fn first(&self) -> &T {
        match self {
            Self::Capture(value) => value,
            Self::Rgb(inputs) => inputs[0].first(),
        }
    }

    pub fn leaves(&self) -> impl Iterator<Item = &T> {
        let mut pending = vec![self];
        std::iter::from_fn(move || {
            while let Some(node) = pending.pop() {
                match node {
                    Self::Capture(value) => return Some(value),
                    Self::Rgb(inputs) => pending.extend(inputs.iter().rev()),
                }
            }
            None
        })
    }

    pub fn map<'a, U>(&'a self, mut f: impl FnMut(&'a T) -> U) -> Inputs<U> {
        self.map_with(&mut f)
    }

    fn map_with<'a, U>(&'a self, f: &mut impl FnMut(&'a T) -> U) -> Inputs<U> {
        match self {
            Self::Capture(value) => Inputs::Capture(f(value)),
            Self::Rgb(inputs) => {
                Inputs::Rgb(Box::new(inputs.each_ref().map(|child| child.map_with(f))))
            }
        }
    }

    // Each successful leaf stays leased while acquiring its siblings. Dropping
    // this future releases completed inputs and the outstanding provider wait.
    #[cfg(feature = "raw")]
    pub(crate) async fn acquire<'a, U, E, Fut>(
        &'a self,
        load: impl Fn(&'a T) -> Fut,
    ) -> Result<Inputs<U>, E>
    where
        Fut: Future<Output = Result<U, E>>,
    {
        self.acquire_with(&load).await
    }

    #[cfg(feature = "raw")]
    async fn acquire_with<'a, U, E, Fut>(
        &'a self,
        load: &impl Fn(&'a T) -> Fut,
    ) -> Result<Inputs<U>, E>
    where
        Fut: Future<Output = Result<U, E>>,
    {
        Ok(match self {
            Self::Capture(value) => Inputs::Capture(load(value).await?),
            Self::Rgb(inputs) => {
                let [r, g, b] = inputs.as_ref();
                Inputs::Rgb(Box::new([
                    Box::pin(r.acquire_with(load)).await?,
                    Box::pin(g.acquire_with(load)).await?,
                    Box::pin(b.acquire_with(load)).await?,
                ]))
            }
        })
    }

    #[cfg(any(feature = "project", feature = "raw"))]
    pub(crate) fn corresponds<U>(
        &self,
        other: &Inputs<U>,
        compare: impl Fn(&T, &U) -> bool + Copy,
    ) -> bool {
        match (self, other) {
            (Self::Capture(a), Inputs::Capture(b)) => compare(a, b),
            (Self::Rgb(a), Inputs::Rgb(b)) => a
                .iter()
                .zip(b.iter())
                .all(|(a, b)| a.corresponds(b, compare)),
            _ => false,
        }
    }
}

#[cfg(feature = "project")]
impl crate::project::Source {
    pub fn inputs<T>(&self, f: impl Fn(&crate::project::Capture) -> T + Copy) -> Inputs<T> {
        match self {
            Self::Capture(capture) => Inputs::Capture(f(capture)),
            Self::Rgb { inputs } => {
                Inputs::Rgb(Box::new(inputs.each_ref().map(|child| child.inputs(f))))
            }
        }
    }
}
