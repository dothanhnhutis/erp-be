//! Lô nội bộ: tra cứu + gắn / gỡ lô NCC. Lô chỉ sinh ra khi ghi sổ phiếu nhập / tồn đầu kỳ;
//! trạng thái QC đổi qua luồng QC riêng.

use domain::{
    permissions::{LotUpdate, StockView},
    repositories::stock::{LotRepo, LotWrite},
};
use uuid::Uuid;

use super::LOT_NOT_FOUND;
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        stock::{LotDetailResponse, LotListQuery, LotResponse, UpdateLotRequest},
    },
    errors::AppError,
    services::user_service::NOTHING_TO_UPDATE,
};

pub const VENDOR_LOT_MISSING: &str = "Lô NCC không tồn tại";
pub const VENDOR_LOT_OTHER_ITEM: &str = "Lô NCC thuộc hàng hoá khác";
pub const VENDOR_LOT_OTHER_VENDOR: &str =
    "Lô NCC thuộc nhà cung cấp khác với nhà cung cấp trên phiếu nhập";
pub const LOT_QC_DONE: &str =
    "Lô đã qua QC, không đổi hoặc gỡ lô NCC được (chỉ gắn được khi lô chưa có lô NCC)";

pub struct LotService<R: LotRepo> {
    repo: R,
}

impl<R: LotRepo> LotService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    /// `GET /lots`
    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        query: LotListQuery,
    ) -> Result<Page<LotResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let result = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            result.items.into_iter().map(Into::into).collect(),
            page,
            result.total,
        ))
    }

    /// `GET /lots/{id}`
    pub async fn get(
        &self,
        _granted: Granted<StockView>,
        id: Uuid,
    ) -> Result<LotDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))
    }

    /// `PATCH /lots/{id}`: gắn / gỡ lô NCC.
    pub async fn update(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateLotRequest,
    ) -> Result<LotDetailResponse, AppError> {
        let Some(vendor_lot_id) = req.vendor_lot_id else {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        };
        let detail = match self
            .repo
            .set_vendor_lot(id, vendor_lot_id, &actor.audit_id())
            .await?
        {
            LotWrite::Done(detail) => detail,
            LotWrite::NotFound => return Err(AppError::NotFound(LOT_NOT_FOUND.into())),
            LotWrite::VendorLotNotFound => {
                return Err(AppError::Validation(VENDOR_LOT_MISSING.into()));
            }
            LotWrite::VendorLotOtherItem => {
                return Err(AppError::Validation(VENDOR_LOT_OTHER_ITEM.into()));
            }
            LotWrite::VendorLotOtherVendor => {
                return Err(AppError::Validation(VENDOR_LOT_OTHER_VENDOR.into()));
            }
            LotWrite::QcDone => return Err(AppError::Conflict(LOT_QC_DONE.into())),
        };
        tracing::info!(actor = %actor.audit_id(), lot_id = %id, ?vendor_lot_id, "đã đổi lô NCC của lô");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::stock::{LotDetail, LotRecord},
        pagination::{PageRequest, Paged},
        repositories::{
            RepoError,
            stock::{LotFilter, LotRepo, LotWrite},
        },
    };

    use super::*;

    struct FakeLots {
        calls: Mutex<Vec<(Uuid, Option<Uuid>)>>,
        result: LotWrite<()>,
    }

    impl LotRepo for FakeLots {
        async fn list(&self, _: &LotFilter, _: PageRequest) -> Result<Paged<LotRecord>, RepoError> {
            unreachable!()
        }

        async fn find(&self, _: Uuid) -> Result<Option<LotDetail>, RepoError> {
            Ok(None)
        }

        async fn set_vendor_lot(
            &self,
            lot_id: Uuid,
            vendor_lot_id: Option<Uuid>,
            _: &str,
        ) -> Result<LotWrite<LotDetail>, RepoError> {
            self.calls.lock().unwrap().push((lot_id, vendor_lot_id));
            Ok(match &self.result {
                LotWrite::NotFound => LotWrite::NotFound,
                LotWrite::QcDone => LotWrite::QcDone,
                LotWrite::VendorLotOtherItem => LotWrite::VendorLotOtherItem,
                _ => LotWrite::VendorLotNotFound,
            })
        }
    }

    fn grant() -> Granted<LotUpdate> {
        Actor::System.require().unwrap()
    }

    fn service(result: LotWrite<()>) -> LotService<FakeLots> {
        LotService::new(FakeLots {
            calls: Mutex::new(Vec::new()),
            result,
        })
    }

    #[tokio::test]
    async fn update_requires_a_change_and_maps_repo_results() {
        let id = Uuid::now_v7();
        let svc = service(LotWrite::QcDone);
        let empty = UpdateLotRequest {
            vendor_lot_id: None,
        };
        let err = svc
            .update(grant(), &Actor::System, id, empty)
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == NOTHING_TO_UPDATE));
        assert!(svc.repo.calls.lock().unwrap().is_empty());

        let detach = || UpdateLotRequest {
            vendor_lot_id: Some(None),
        };
        let err = svc
            .update(grant(), &Actor::System, id, detach())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m == LOT_QC_DONE));
        assert_eq!(*svc.repo.calls.lock().unwrap(), [(id, None)]);

        let err = service(LotWrite::NotFound)
            .update(grant(), &Actor::System, id, detach())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == LOT_NOT_FOUND));
        let err = service(LotWrite::VendorLotOtherItem)
            .update(grant(), &Actor::System, id, detach())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Validation(m) if m == VENDOR_LOT_OTHER_ITEM));
    }
}
