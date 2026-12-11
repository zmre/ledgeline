use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("recipe: {0}")]
    Recipe(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("http: {0}")]
    Http(String),
    #[error("auth: {0}")]
    Auth(String),
    #[error("spec: {0}")]
    Spec(String),
    #[error("shape: {0}")]
    Shape(String),
    #[error("csv: {0}")]
    Csv(#[from] csv::Error),
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
