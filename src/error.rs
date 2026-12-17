//! Errors carry the exit code of design section 8.5.

use std::fmt;

pub const USAGE: u8 = 2;
pub const NOT_FOUND: u8 = 3;
pub const CONFLICT: u8 = 4;
pub const DIFFERS: u8 = 6;
pub const BUSY: u8 = 7;
pub const TRIGGER: u8 = 8;

#[derive(Debug)]
pub struct Error {
    pub code: u8,
    pub msg: String,
}

impl Error {
    pub fn new(code: u8, msg: impl Into<String>) -> Self {
        Error { code, msg: msg.into() }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl From<String> for Error {
    fn from(msg: String) -> Self {
        Error { code: 1, msg }
    }
}

impl From<&str> for Error {
    fn from(msg: &str) -> Self {
        Error { code: 1, msg: msg.into() }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error { code: 1, msg: e.to_string() }
    }
}

pub type Result<T> = std::result::Result<T, Error>;
