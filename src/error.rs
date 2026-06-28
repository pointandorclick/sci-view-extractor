use thiserror::Error;

#[derive(Error, Debug)]
pub enum SciError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid resource map: {0}")]
    InvalidMap(String),

    #[error("Invalid resource: {0}")]
    InvalidResource(String),

    #[error("Unsupported SCI version: {0}")]
    UnsupportedVersion(String),

    #[error("Decompression error: {0}")]
    DecompressionError(String),

    #[error("Invalid PIC resource: {0}")]
    InvalidPic(String),

    #[error("Render error: {0}")]
    RenderError(String),

    #[error("Invalid palette: {0}")]
    InvalidPalette(String),

    #[error("PNG encoding error: {0}")]
    PngError(String),
}
