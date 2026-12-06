use core::fmt;
use core::num::NonZeroU16;

#[derive(Eq, PartialEq, Copy, Clone)]
pub struct Error(NonZeroU16);

macro_rules! define_errors {
    ($($name:ident = $code:literal),* $(,)?) => {
        impl Error {
            $(
                pub const $name: Self = Self::new($code);
            )*

            pub const fn as_str(self) -> &'static str {
                match self.0.get() {
                    $($code => stringify!($name),)*
                    _ => "UNKNOWN_ERROR",
                }
            }
        }
    };
}

define_errors! {
    NOT_PERMITTED = 1,
    TEMPORARILY_UNAVAILABLE = 11,
    BAD_ADDRESS = 14,
    INVALID_ARGUMENTS = 22,
    NOT_IMPLEMENTED = 38,
}

impl Error {
    const fn new(code: u16) -> Self {
        match NonZeroU16::new(code) {
            Some(n) => Self(n),
            None => panic!("error number must be nonzero"),
        }
    }

    #[inline]
    pub const fn encode(self) -> usize {
        (self.0.get() as usize).wrapping_neg()
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Error::{}({})", self.as_str(), self.0)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl TryFrom<usize> for Error {
    type Error = ();

    fn try_from(code: usize) -> Result<Self, Self::Error> {
        let code = u16::try_from(code).map_err(|_| ())?;
        NonZeroU16::new(code).map(Self).ok_or(())
    }
}

#[inline]
pub const fn encode_result(res: Result<usize, Error>) -> usize {
    match res {
        Ok(val) => val,
        Err(err) => err.encode(),
    }
}

pub fn decode_with_result(result: usize) -> Result<usize, Error> {
    if result > usize::MAX - 4095 {
        let err = Error::try_from(result.wrapping_neg()).expect("cannot fail since wrapping_neg results in a nonzero u16");
        Err(err)
    } else {
        Ok(result)
    }
}
