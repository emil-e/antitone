/// Failures while inspecting, loading, or retaining a physical source.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    InvalidParameter(&'static str),
    NumericalOverflow,
    Raw(String),
    Unavailable(&'static str),
    Acquisition(String),
}

impl From<antitone_raw::Error> for Error {
    fn from(error: antitone_raw::Error) -> Self {
        match error {
            antitone_raw::Error::Raw(message) => Self::Raw(message),
            antitone_raw::Error::InvalidParameter(message) => Self::InvalidParameter(message),
            antitone_raw::Error::NumericalOverflow => Self::NumericalOverflow,
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidParameter(message) => write!(f, "Invalid parameter: {message}"),
            Self::NumericalOverflow => f.write_str("Processing exceeded the finite numeric range"),
            Self::Raw(message) => write!(f, "RAW development: {message}"),
            Self::Unavailable(message) => f.write_str(message),
            Self::Acquisition(message) => write!(f, "Source acquisition: {message}"),
        }
    }
}

impl std::error::Error for Error {}
