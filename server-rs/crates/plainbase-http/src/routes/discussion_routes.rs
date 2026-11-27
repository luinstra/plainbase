//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/routes/DiscussionRoutes.kt`.

use axum::response::Response;
use http::{HeaderValue, Method, StatusCode, Uri, header};
use plainbase_protocol::ErrorCodes;

use super::respond_error;
use super::route_support::respond_unhandled_route_error;

const DISCUSSION_CONTENT_UNREADABLE_RETRY_AFTER_SECONDS: u32 = 30;

/// Answer the same refusal envelope for discussion reads and write outcomes.
pub fn respond_discussion_refusal(method: &Method, uri: &Uri, status: i32, code: &str) -> Response {
    let status = match StatusCode::from_bytes(status.to_string().as_bytes()) {
        Ok(status) => status,
        Err(error) => return respond_unhandled_route_error(method, uri, &error),
    };
    let unreadable = code == ErrorCodes::CONTENT_UNREADABLE;
    let mut response = if unreadable {
        respond_error(
            method,
            status,
            code,
            "Discussion content is temporarily unreadable; retry shortly",
        )
    } else {
        respond_error(
            method,
            status,
            code,
            &format!("Discussion request refused: {code}"),
        )
    };
    if status == StatusCode::SERVICE_UNAVAILABLE && unreadable {
        response.headers_mut().insert(
            header::RETRY_AFTER,
            HeaderValue::from(DISCUSSION_CONTENT_UNREADABLE_RETRY_AFTER_SECONDS),
        );
    }
    response
}
