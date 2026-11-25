#[derive(Debug)]
pub enum TransformCreationError {
    WrongParameter {
        key: &'static str,
        reason: &'static str,
    },
    WrongSize {
        reason: &'static str,
    },
    WrongDstRange,
    NotReversible,
    NotImplemented,
}

#[derive(Debug)]
pub enum TransformError {
    SourceFailed,
    DataCorrupted,
    UnexpectedEof,
}
