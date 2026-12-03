use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode, header};
use plainbase_domain::compat;
use tower::ServiceExt;

use super::support::rest::BoxError;

pub async fn get(client: &Router, path: &str) -> Result<Response, BoxError> {
    get_with_accept(client, path, None).await
}

pub async fn get_with_accept(
    client: &Router,
    path: &str,
    accept: Option<&str>,
) -> Result<Response, BoxError> {
    let mut request = Request::get(path);
    if let Some(accept) = accept {
        request = request.header(header::ACCEPT, accept);
    }
    Ok(client.clone().oneshot(request.body(Body::empty())?).await?)
}

/// For requests made by the default client, follow the router's own redirect targets.
pub async fn get_following_redirects(client: &Router, path: &str) -> Result<Response, BoxError> {
    get_following_redirects_with_accept(client, path, None).await
}

pub async fn get_following_redirects_with_accept(
    client: &Router,
    path: &str,
    accept: Option<&str>,
) -> Result<Response, BoxError> {
    get_following_redirects_with(path, async |target| {
        get_with_accept(client, target, accept).await
    })
    .await
}

pub async fn get_following_redirects_with(
    path: &str,
    send: impl AsyncFn(&str) -> Result<Response, BoxError>,
) -> Result<Response, BoxError> {
    let mut response = send(path).await?;
    for _ in 0..20 {
        if !matches!(
            response.status(),
            StatusCode::MOVED_PERMANENTLY
                | StatusCode::FOUND
                | StatusCode::SEE_OTHER
                | StatusCode::TEMPORARY_REDIRECT
                | StatusCode::PERMANENT_REDIRECT
        ) {
            return Ok(response);
        }
        let Some(location) = response.headers().get(header::LOCATION) else {
            return Ok(response);
        };
        // Requests in this harness stay on the same router and keep their original headers.
        response = send(location.to_str()?).await?;
    }
    Err("default REST client exceeded its redirect limit".into())
}

pub async fn body_as_text(response: Response) -> Result<String, BoxError> {
    if response.headers().contains_key(header::CONTENT_TYPE) {
        return super::read_assertions::body_as_text(response).await;
    }
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(compat::decode_to_string(&bytes))
}
