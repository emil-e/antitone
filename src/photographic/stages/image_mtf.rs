//! Gaussian image-response model and its input neighbourhood.
use crate::processing_support::Support;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageMtfParameters {
    pub sigma: f64,
}

impl ImageMtfParameters {
    #[cfg(feature = "gpu")]
    pub(crate) fn compose(
        self,
        input: crate::evaluation::Value,
    ) -> Result<crate::evaluation::Value, crate::Error> {
        crate::gaussian::operation::blur(input, self.sigma)
    }

    pub fn support(self, pitch: [f64; 2]) -> Support {
        Support(crate::gaussian::support(self.sigma, pitch))
    }
}
