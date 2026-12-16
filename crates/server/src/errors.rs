//! 操作に共通の誤りの作り方。
use actions_stopwatch_sdk::error::{
    GetCollectorStateError, GetRunError, InternalError, ListCollectorEventsError, ListReposError,
    ListRunTimelinesError, ListRunsError, NotFound, PutRepoError, RemoveRepoError, Unavailable,
    ValidationException,
};
use axum::http::{HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};

/// 生成した層の外（守りの層）で返す誤りの答え。生成した層の誤りと同じ restJson1 の形にする:
/// header `X-Amzn-Errortype` に定義の型の名（`kind`）、本文は JSON の `{"message":…}`。
pub fn reply(status: StatusCode, kind: &'static str, message: &str) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (HeaderName::from_static("x-amzn-errortype"), kind),
        ],
        serde_json::json!({ "message": message }).to_string(),
    )
        .into_response()
}

/// 操作の失敗。
#[derive(Debug)]
pub enum Failure {
    /// 中身の誤り（400）。
    Invalid(String),
    /// 名指した物が無い（404）。
    NotFound(String),
    Store(actions_stopwatch_store::Error),
}

impl From<actions_stopwatch_store::Error> for Failure {
    fn from(e: actions_stopwatch_store::Error) -> Self {
        Self::Store(e)
    }
}

fn validation(message: String) -> ValidationException {
    ValidationException {
        message,
        field_list: None,
    }
}

fn busy() -> Unavailable {
    Unavailable {
        message: "混んでいる。少し待ってから送り直す".to_owned(),
    }
}

/// 訳は記録に書き、答えは決まった字にする（中の誤りの字を外に出さない）。
fn internal(error: &dyn std::fmt::Display) -> InternalError {
    tracing::error!(%error, "internal failure");
    InternalError {
        message: "server の中で失敗した".to_owned(),
    }
}

/// 名指す物のある操作の誤り。
macro_rules! from_failure {
    ($($error:ident),*) => {$(
        impl From<Failure> for $error {
            fn from(failure: Failure) -> Self {
                match failure {
                    Failure::Invalid(message) => Self::ValidationException(validation(message)),
                    Failure::NotFound(message) => Self::NotFound(NotFound { message }),
                    Failure::Store(e) if e.is_busy() => Self::Unavailable(busy()),
                    Failure::Store(e) => Self::InternalError(internal(&e)),
                }
            }
        }
    )*};
}

from_failure!(
    RemoveRepoError,
    ListRunsError,
    GetRunError,
    ListRunTimelinesError
);

/// 名指す物の無い操作の誤り。
macro_rules! from_failure_without_target {
    ($($error:ident),*) => {$(
        impl From<Failure> for $error {
            fn from(failure: Failure) -> Self {
                match failure {
                    Failure::Invalid(message) | Failure::NotFound(message) => {
                        Self::ValidationException(validation(message))
                    }
                    Failure::Store(e) if e.is_busy() => Self::Unavailable(busy()),
                    Failure::Store(e) => Self::InternalError(internal(&e)),
                }
            }
        }
    )*};
}

from_failure_without_target!(PutRepoError, ListCollectorEventsError);

/// 引数の無い操作の誤り。
macro_rules! from_failure_without_input {
    ($($error:ident),*) => {$(
        impl From<Failure> for $error {
            fn from(failure: Failure) -> Self {
                match failure {
                    Failure::Store(e) if e.is_busy() => Self::Unavailable(busy()),
                    Failure::Store(e) => Self::InternalError(internal(&e)),
                    // 引数が無いので、ここには来ない。
                    Failure::Invalid(message) | Failure::NotFound(message) => {
                        Self::InternalError(internal(&message))
                    }
                }
            }
        }
    )*};
}

from_failure_without_input!(ListReposError, GetCollectorStateError);
