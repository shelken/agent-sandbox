use std::fmt;

pub type Result<T> = std::result::Result<T, SbError>;

#[derive(Debug)]
pub struct SbError(pub String);

impl SbError {
    pub fn msg(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}
#[macro_export]
macro_rules! bail {
    ($($arg:tt)*) => {
        return Err($crate::error::SbError(format!($($arg)*)))
    };
}
impl fmt::Display for SbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SbError {}

macro_rules! from_error {
    ($($ty:ty),*) => {$(impl From<$ty> for SbError {
        fn from(error: $ty) -> Self {
            Self(error.to_string())
        }
    })*};
}

from_error!(std::io::Error, serde_json::Error);
