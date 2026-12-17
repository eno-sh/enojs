use thiserror::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ErrorKind {
    Error = 0,
    TypeError = 1,
    RangeError = 2,
    SyntaxError = 3,
    ReferenceError = 4,
}

#[derive(Error, Debug)]
pub enum EnoJsError {
    #[error("JavaScript exception: {formatted}")]
    JsException { formatted: String },

    #[error("VM creation failed")]
    VmInitFailed,

    #[error("Invalid UTF-8 or FFI conversion error: {0}")]
    Conversion(String),
}
