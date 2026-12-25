//! `GET /licences/{file}`: Salsa's licence and its notices of the works of others, for anyone.
//!
//! The server's binary and the client builds it offers (`/download/`) are each passed on with
//! `LICENSE`, `NOTICE` and `THIRD-PARTY-NOTICES`: here they are beside the download, and for
//! whoever uses the app. They are the texts built into this binary (`salsa-notices`), so they
//! are this build's, whatever is on its disk.

use axum::extract::Path;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};

/// `GET /licences/{file}`: the text of `LICENSE`, `NOTICE` or `THIRD-PARTY-NOTICES`.
pub(crate) async fn file(Path(file): Path<String>) -> Response {
    let Some(text) = salsa_notices::text(&file) else {
        return (StatusCode::NOT_FOUND, "no such file").into_response();
    };
    let mut response = text.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
}
