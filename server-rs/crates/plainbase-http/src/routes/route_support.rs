//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/RouteSupport.kt`.

use axum::body::{Body, HttpBody};
use axum::response::{IntoResponse, Response};
use http::{HeaderValue, Method, StatusCode, header};
use plainbase_protocol::{ErrorBody, ErrorEnvelope};
use serde::Serialize;

/// Encode before choosing the response status. The REST DTOs include nulls and defaults explicitly.
pub fn respond_rest(
    method: &Method,
    status: StatusCode,
    value: &(impl Serialize + ?Sized),
) -> Result<Response, serde_json::Error> {
    let bytes = serde_json::to_vec(value)?;
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        ),
        (header::CONTENT_LENGTH, HeaderValue::from(bytes.len())),
    ];
    Ok(respond_head_aware(
        method,
        (status, headers, bytes).into_response(),
    ))
}

/// Preserve the GET representation metadata on HEAD without sending bytes onto the connection.
pub fn respond_head_aware(method: &Method, mut response: Response) -> Response {
    if *method == Method::HEAD {
        let length = response.body().size_hint().exact();
        if let Some(length) = length {
            response
                .headers_mut()
                .entry(header::CONTENT_LENGTH)
                .or_insert_with(|| HeaderValue::from(length));
        }
        *response.body_mut() = Body::empty();
    }
    response
}

/// Answer with the uniform REST error envelope, including for all-method refusals.
pub fn respond_error(method: &Method, status: StatusCode, code: &str, message: &str) -> Response {
    let envelope = ErrorEnvelope {
        error: ErrorBody {
            code: code.to_owned(),
            message: message.to_owned(),
        },
    };
    // Both fields are strings and the JSON writer targets memory.
    respond_rest(method, status, &envelope)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;

    #[tokio::test]
    async fn head_keeps_status_type_and_length_with_an_empty_body() {
        let bytes = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/route-boundary/head-body.txt"
        ));
        assert_eq!(bytes.lines().count(), 1);
        let get = (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/plain; charset=UTF-8")],
            bytes,
        )
            .into_response();
        let head = respond_head_aware(&Method::HEAD, get);
        assert_eq!(head.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            head.headers()[header::CONTENT_TYPE],
            "text/plain; charset=UTF-8"
        );
        assert_eq!(head.headers()[header::CONTENT_LENGTH], "18");
        assert!(to_bytes(head.into_body(), 0).await.unwrap().is_empty());
    }
}
