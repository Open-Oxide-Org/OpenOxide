/// The exit codes scripts rely on. `clap` itself exits with `Usage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    General = 1,
    Usage = 2,
    Auth = 3,
    NotFound = 4,
    Conflict = 5,
    DeployFailed = 6,
    Timeout = 7,
}

impl Exit {
    pub fn code(self) -> u8 {
        self as u8
    }
}

#[derive(Debug)]
pub struct Error {
    pub exit: Exit,
    pub message: String,
}

impl Error {
    pub fn new(exit: Exit, message: impl Into<String>) -> Self {
        Self {
            exit,
            message: message.into(),
        }
    }

    pub fn general(message: impl Into<String>) -> Self {
        Self::new(Exit::General, message)
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(Exit::Usage, message)
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::general(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
