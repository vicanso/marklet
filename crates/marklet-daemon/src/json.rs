use std::ops::{Deref, DerefMut};

use axum::body::Bytes;
use axum::extract::{FromRequest, OptionalFromRequest, Request};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde::Serialize;

/// Lightweight JSON extractor/responder using `serde_json` directly without `serde_path_to_error`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Json<T>(pub T);

impl<T> Deref for Json<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for Json<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> From<T> for Json<T> {
    fn from(inner: T) -> Self {
        Self(inner)
    }
}

fn is_json_content_type(headers: &axum::http::HeaderMap) -> bool {
    let Some(val) = headers.get(header::CONTENT_TYPE) else {
        return false;
    };
    let Ok(s) = val.to_str() else {
        return false;
    };
    let essence = s.split(';').next().unwrap_or("").trim();
    let Some((ty, sub)) = essence.split_once('/') else {
        return false;
    };
    let ty = ty.trim();
    let sub = sub.trim();
    ty.eq_ignore_ascii_case("application")
        && (sub.eq_ignore_ascii_case("json")
            || (sub.len() > 5 && sub[sub.len() - 5..].eq_ignore_ascii_case("+json")))
}

#[inline(never)]
async fn extract_json_bytes(req: Request) -> Result<Bytes, Response> {
    if !is_json_content_type(req.headers()) {
        return Err((
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "Expected request with `Content-Type: application/json`",
        )
            .into_response());
    }
    <Bytes as FromRequest<()>>::from_request(req, &())
        .await
        .map_err(IntoResponse::into_response)
}

#[inline(never)]
async fn extract_optional_json_bytes(req: Request) -> Result<Option<Bytes>, Response> {
    if req.headers().get(header::CONTENT_TYPE).is_none() {
        return Ok(None);
    }
    extract_json_bytes(req).await.map(Some)
}

#[inline(never)]
fn decode_error_response(err: serde_json::Error) -> Response {
    if err.is_data() {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            format!("Failed to deserialize the JSON body into the target type: {err}"),
        )
            .into_response()
    } else {
        (
            StatusCode::BAD_REQUEST,
            format!("Failed to parse the request body as JSON: {err}"),
        )
            .into_response()
    }
}

#[inline(never)]
fn encode_json_response(res: Result<Vec<u8>, serde_json::Error>) -> Response {
    match res {
        Ok(buf) => ([(header::CONTENT_TYPE, "application/json")], buf).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()).into_response(),
    }
}

impl<T, S> FromRequest<S> for Json<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let bytes = extract_json_bytes(req).await?;
        serde_json::from_slice(&bytes)
            .map(Json)
            .map_err(decode_error_response)
    }
}

impl<T, S> OptionalFromRequest<S> for Json<T>
where
    T: DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, _state: &S) -> Result<Option<Self>, Self::Rejection> {
        let Some(bytes) = extract_optional_json_bytes(req).await? else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes)
            .map(|v| Some(Json(v)))
            .map_err(decode_error_response)
    }
}

impl<T> IntoResponse for Json<T>
where
    T: Serialize,
{
    fn into_response(self) -> Response {
        encode_json_response(serde_json::to_vec(&self.0))
    }
}
