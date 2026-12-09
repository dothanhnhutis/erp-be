use application::{
    authz::{Actor, Granted},
    errors::AppError,
};
use axum::{extract::FromRequestParts, http::request::Parts};
use domain::permissions::Permission;

use crate::errors::ApiError;

/// `Actor` do middleware `require_auth` gắn vào extensions.
fn actor(parts: &Parts) -> Result<&Actor, ApiError> {
    parts
        .extensions
        .get::<Actor>()
        .ok_or_else(|| ApiError::Domain(AppError::Unauthorized("Thiếu thông tin xác thực".into())))
}

/// Actor hiện tại — truyền xuống service cho các luật theo dữ liệu và audit.
#[derive(Debug, Clone)]
pub struct CurrentActor(pub Actor);

impl<S> FromRequestParts<S> for CurrentActor
where
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        actor(parts).cloned().map(CurrentActor)
    }
}

/// Cổng quyền thô cho một handler: thiếu permission `P` → 403.
/// Thành công trả [`Granted<P>`] để truyền vào service (service đòi bằng chứng này trong chữ ký).
///
/// Đặt TRƯỚC extractor body để user không có quyền nhận 403 thay vì lỗi validate 422:
/// ```ignore
/// async fn handler(Require(granted): Require<UserCreate>, ValidatedBodyJson(body): ...) { ... }
/// ```
pub struct Require<P: Permission>(pub Granted<P>);

impl<S, P> FromRequestParts<S> for Require<P>
where
    S: Send + Sync,
    P: Permission,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Require(actor(parts)?.require::<P>()?))
    }
}

/// Cổng quyền thô "một trong hai": thiếu cả `A` lẫn `B` → 403 (trước khi đọc body).
/// Dùng khi một endpoint gộp hai thao tác cần quyền khác nhau; service tự kiểm quyền của từng
/// phần body được gửi.
pub struct RequireAny<A: Permission, B: Permission>(std::marker::PhantomData<(A, B)>);

impl<S, A, B> FromRequestParts<S> for RequireAny<A, B>
where
    S: Send + Sync,
    A: Permission,
    B: Permission,
{
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let actor = actor(parts)?;
        if !actor.has(B::CODE) {
            actor.require::<A>()?;
        }
        Ok(RequireAny(std::marker::PhantomData))
    }
}
