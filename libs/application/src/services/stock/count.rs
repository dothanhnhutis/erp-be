//! Phiếu kiểm kê: nháp → bắt đầu đếm (khoá vị trí, chụp tồn sổ) → nhập số đếm → ghi sổ / huỷ.
//!
//! Đếm mù: người không có `STOCK_COUNT_POST` không thấy tồn sổ và chênh lệch trong mọi phản
//! hồi chi tiết.

use domain::{
    entities::stock_count::CountStatus,
    permissions::{
        StockCountCreate, StockCountDelete, StockCountPost, StockCountUpdate, StockCountView, codes,
    },
    repositories::stock_count::{
        CountLinePatch, CountLineRejection, CountScope, CountScopeRejection, CountWrite,
        NewCountLine, NewStockCount, StockCountPatch, StockCountRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{CANCEL_REASON_REQUIRED, bins_counting_error, listed, shortfall_error};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        stock::CancelStockDocRequest,
        stock_count::{
            AddCountLineRequest, CreateStockCountRequest, StockCountDetailResponse,
            StockCountListQuery, StockCountResponse, UpdateCountLineRequest,
            UpdateStockCountRequest,
        },
    },
    errors::AppError,
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const COUNT_NOT_FOUND: &str = "Không tìm thấy phiếu kiểm kê";
pub const COUNT_LINE_NOT_FOUND: &str = "Không tìm thấy dòng trong phiếu kiểm kê";
pub const USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, đếm, ghi sổ hoặc huỷ phiếu kiểm kê";
pub const BIN_REQUIRES_ZONE: &str = "Kiểm kê một vị trí phải chọn cả khu vực của vị trí đó";
pub const SCOPE_REQUIRES_LOCATION: &str =
    "Đổi phạm vi kiểm kê phải gửi kho (location_id), kèm khu vực / vị trí nếu có";
pub const LOCATION_NOT_FOUND: &str = "Kho không tồn tại";
pub const ZONE_NOT_IN_LOCATION: &str = "Khu vực không tồn tại hoặc không thuộc kho đã chọn";
pub const BIN_NOT_IN_ZONE: &str = "Vị trí không tồn tại hoặc không thuộc khu vực đã chọn";
pub const NO_BINS: &str = "Phạm vi kiểm kê không có vị trí nào";
pub const INVALID_COUNTED_QTY: &str =
    "Số đếm phải từ 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const LOT_NOT_FOUND: &str = "Không tìm thấy lô";
pub const BIN_NOT_FOUND: &str = "Vị trí không tồn tại";
pub const BIN_OUT_OF_SCOPE: &str = "Vị trí nằm ngoài phạm vi của phiếu kiểm kê";

/// Khớp cột `counted_qty_base NUMERIC(18, 6)`, ≥ 0.
const COUNTED_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
    int_digits: 12,
    allow_zero: true,
};

#[derive(Debug, Clone, Copy)]
enum Op {
    Update,
    Delete,
    Start,
    Count,
    Post,
    Cancel,
}

pub(crate) fn count_status_label(status: CountStatus) -> &'static str {
    match status {
        CountStatus::Draft => "nháp",
        CountStatus::Counting => "đang đếm",
        CountStatus::Posted => "đã ghi sổ",
        CountStatus::Cancelled => "đã huỷ",
    }
}

fn wrong_status(op: Op, status: CountStatus) -> AppError {
    let label = count_status_label(status);
    AppError::Conflict(match op {
        Op::Update => format!("Chỉ sửa được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Delete => format!("Chỉ xoá được phiếu nháp (phiếu đang ở trạng thái {label})"),
        Op::Start => {
            format!("Chỉ bắt đầu đếm được phiếu nháp (phiếu đang ở trạng thái {label})")
        }
        Op::Count => {
            format!("Chỉ nhập số đếm khi phiếu đang đếm (phiếu đang ở trạng thái {label})")
        }
        Op::Post => format!("Chỉ ghi sổ được phiếu đang đếm (phiếu đang ở trạng thái {label})"),
        Op::Cancel => format!(
            "Chỉ huỷ được phiếu đang đếm hoặc đã ghi sổ (phiếu đang ở trạng thái {label}); \
             phiếu nháp hãy xoá"
        ),
    })
}

fn map_write<T>(written: CountWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        CountWrite::Done(value) => Ok(value),
        CountWrite::NotFound => Err(AppError::NotFound(COUNT_NOT_FOUND.into())),
        CountWrite::LineNotFound => Err(AppError::NotFound(COUNT_LINE_NOT_FOUND.into())),
        CountWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        CountWrite::ScopeRejected(r) => Err(AppError::Validation(
            match r {
                CountScopeRejection::LocationNotFound => LOCATION_NOT_FOUND,
                CountScopeRejection::ZoneNotInLocation => ZONE_NOT_IN_LOCATION,
                CountScopeRejection::BinNotInZone => BIN_NOT_IN_ZONE,
            }
            .into(),
        )),
        CountWrite::LineRejected(r) => Err(AppError::Validation(match r {
            CountLineRejection::LotNotFound => LOT_NOT_FOUND.into(),
            CountLineRejection::BinNotFound => BIN_NOT_FOUND.into(),
            CountLineRejection::BinOutOfScope => BIN_OUT_OF_SCOPE.into(),
            CountLineRejection::Duplicate(no) => {
                format!("Lô này tại vị trí này đã có ở dòng {no} — hãy nhập số đếm vào dòng đó")
            }
        })),
        CountWrite::NoBins => Err(AppError::Validation(NO_BINS.into())),
        CountWrite::BinsCounting(bins) => Err(match op {
            Op::Start => AppError::Conflict(format!(
                "Không bắt đầu đếm được vì vị trí đang thuộc phiếu kiểm kê khác: {}",
                listed(bins)
            )),
            _ => bins_counting_error("huỷ phiếu", bins),
        }),
        CountWrite::Uncounted(n) => Err(AppError::Validation(format!(
            "Còn {n} dòng chưa nhập số đếm (vị trí trống hãy nhập 0)"
        ))),
        CountWrite::Shortfall(short) => Err(match op {
            Op::Cancel => shortfall_error("huỷ phiếu", &short),
            _ => super::not_enough_stock_error(&short),
        }),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn scope(
    location_id: Uuid,
    zone_id: Option<Uuid>,
    storage_bin_id: Option<Uuid>,
) -> Result<CountScope, AppError> {
    if storage_bin_id.is_some() && zone_id.is_none() {
        return Err(AppError::Validation(BIN_REQUIRES_ZONE.into()));
    }
    Ok(CountScope {
        location_id,
        zone_id,
        storage_bin_id,
    })
}

fn counted(value: Decimal) -> Result<Decimal, AppError> {
    check_decimal(value, COUNTED_LIMIT, INVALID_COUNTED_QTY)
}

/// Người xem thấy tồn sổ + chênh lệch không (đếm mù).
fn shows_book(actor: &Actor) -> bool {
    actor.has(codes::STOCK_COUNT_POST)
}

pub struct StockCountService<R: StockCountRepo> {
    repo: R,
}

impl<R: StockCountRepo> StockCountService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<StockCountView>,
        query: StockCountListQuery,
    ) -> Result<Page<StockCountResponse>, AppError> {
        super::check_date_range(query.date_from, query.date_to)?;
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<StockCountView>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<StockCountDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(|d| StockCountDetailResponse::new(d, shows_book(actor)))
            .ok_or_else(|| AppError::NotFound(COUNT_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<StockCountCreate>,
        actor: &Actor,
        req: CreateStockCountRequest,
    ) -> Result<StockCountDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        let new = NewStockCount {
            scope: scope(req.location_id, req.zone_id, req.storage_bin_id)?,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
        };
        let detail = map_write(self.repo.create(new, &actor.audit_id()).await?, Op::Update)?;
        tracing::info!(
            actor = %actor.audit_id(), count_id = %detail.count.id,
            count_number = %detail.count.count_number, "đã tạo phiếu kiểm kê"
        );
        Ok(StockCountDetailResponse::new(detail, shows_book(actor)))
    }

    /// Chỉ phiếu nháp.
    pub async fn update(
        &self,
        _granted: Granted<StockCountUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateStockCountRequest,
    ) -> Result<StockCountDetailResponse, AppError> {
        let new_scope = match req.location_id {
            Some(location_id) => Some(scope(location_id, req.zone_id, req.storage_bin_id)?),
            None if req.zone_id.is_some() || req.storage_bin_id.is_some() => {
                return Err(AppError::Validation(SCOPE_REQUIRES_LOCATION.into()));
            }
            None => None,
        };
        let patch = StockCountPatch {
            scope: new_scope,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo.update(id, patch, &actor.audit_id()).await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), count_id = %id, "đã sửa phiếu kiểm kê");
        Ok(StockCountDetailResponse::new(detail, shows_book(actor)))
    }

    pub async fn delete(
        &self,
        _granted: Granted<StockCountDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), count_id = %id, "đã xoá phiếu kiểm kê nháp");
        Ok(())
    }

    /// DRAFT → COUNTING: khoá vị trí trong phạm vi, chụp tồn sổ thành dòng.
    pub async fn start(
        &self,
        _granted: Granted<StockCountUpdate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<StockCountDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo.start(id, user, &actor.audit_id()).await?,
            Op::Start,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), count_id = %id, lines = detail.lines.len(),
            "đã bắt đầu đếm phiếu kiểm kê"
        );
        Ok(StockCountDetailResponse::new(detail, shows_book(actor)))
    }

    pub async fn update_line(
        &self,
        _granted: Granted<StockCountUpdate>,
        actor: &Actor,
        id: Uuid,
        line_id: Uuid,
        req: UpdateCountLineRequest,
    ) -> Result<StockCountDetailResponse, AppError> {
        let user = user_id(actor)?;
        let patch = CountLinePatch {
            counted_qty_base: req.counted_qty_base.map(counted).transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update_line(id, line_id, patch, user, &actor.audit_id())
                .await?,
            Op::Count,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), count_id = %id, line_id = %line_id, "đã nhập số đếm"
        );
        Ok(StockCountDetailResponse::new(detail, shows_book(actor)))
    }

    /// Lô tìm thấy ngoài danh sách.
    pub async fn add_line(
        &self,
        _granted: Granted<StockCountUpdate>,
        actor: &Actor,
        id: Uuid,
        req: AddCountLineRequest,
    ) -> Result<StockCountDetailResponse, AppError> {
        let user = user_id(actor)?;
        let line = NewCountLine {
            lot_id: req.lot_id,
            storage_bin_id: req.storage_bin_id,
            counted_qty_base: counted(req.counted_qty_base)?,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
        };
        let detail = map_write(
            self.repo
                .add_line(id, line, user, &actor.audit_id())
                .await?,
            Op::Count,
        )?;
        tracing::info!(actor = %actor.audit_id(), count_id = %id, "đã thêm dòng kiểm kê");
        Ok(StockCountDetailResponse::new(detail, shows_book(actor)))
    }

    /// COUNTING → POSTED: dòng lệch sinh bút toán điều chỉnh.
    pub async fn post(
        &self,
        _granted: Granted<StockCountPost>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<StockCountDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(self.repo.post(id, user, &actor.audit_id()).await?, Op::Post)?;
        tracing::info!(
            actor = %actor.audit_id(), count_id = %id, lines = detail.lines.len(),
            "đã ghi sổ phiếu kiểm kê"
        );
        Ok(StockCountDetailResponse::new(detail, true))
    }

    /// COUNTING → CANCELLED (mở khoá vị trí) / POSTED → CANCELLED (đảo bút toán).
    pub async fn cancel(
        &self,
        _granted: Granted<StockCountPost>,
        actor: &Actor,
        id: Uuid,
        req: CancelStockDocRequest,
    ) -> Result<StockCountDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(CANCEL_REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), count_id = %id, "đã huỷ phiếu kiểm kê");
        Ok(StockCountDetailResponse::new(detail, true))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use chrono::Utc;
    use domain::{
        entities::{
            item::{ItemRef, ItemType},
            purchase_order::UserRef,
            stock::{LotStatus, LotSummary, StockBinRef},
            stock_count::{StockCountDetail, StockCountLineRecord, StockCountRecord},
            warehouse::{BinType, ParentRef},
        },
        pagination::{PageRequest, Paged},
        repositories::{RepoError, stock_count::StockCountFilter},
    };
    use serde_json::json;

    use super::*;

    fn parent(code: &str) -> ParentRef {
        ParentRef {
            id: Uuid::now_v7(),
            code: code.into(),
            name: code.into(),
            is_active: true,
        }
    }

    fn sample_detail() -> StockCountDetail {
        let user = UserRef {
            id: Uuid::now_v7(),
            username: None,
            email: "u@example.com".into(),
        };
        let now = Utc::now();
        StockCountDetail {
            count: StockCountRecord {
                id: Uuid::now_v7(),
                count_number: "SC2612-0001".into(),
                location: parent("K1"),
                zone: None,
                bin: None,
                status: CountStatus::Counting,
                started_at: Some(now),
                started_by: Some(user.clone()),
                notes: None,
                line_count: 1,
                counted_line_count: 1,
                created_by: user.clone(),
                posted_by: None,
                posted_at: None,
                cancelled_by: None,
                cancelled_at: None,
                cancel_reason: None,
                created_at: now,
                updated_at: now,
            },
            lines: vec![StockCountLineRecord {
                id: Uuid::now_v7(),
                count_id: Uuid::now_v7(),
                line_no: 1,
                item: ItemRef {
                    id: Uuid::now_v7(),
                    code: "GLY".into(),
                    name: "Glycerin".into(),
                    item_type: ItemType::RawMaterial,
                    base_uom_code: "KG".into(),
                    is_active: true,
                },
                lot: LotSummary {
                    id: Uuid::now_v7(),
                    lot_code: "L1".into(),
                    status: LotStatus::Released,
                    vendor_lot_code: None,
                    expiry: None,
                    is_expired: false,
                    received_at: now,
                },
                bin: StockBinRef {
                    id: Uuid::now_v7(),
                    code: "A01".into(),
                    name: "A01".into(),
                    bin_type: BinType::Preservation,
                    zone: parent("NL"),
                    location: parent("K1"),
                    is_usable: true,
                },
                system_qty_base: "10".parse().unwrap(),
                counted_qty_base: Some("8".parse().unwrap()),
                diff_qty_base: Some("-2".parse().unwrap()),
                counted_at: Some(now),
                counted_by: Some(user),
                notes: None,
                created_at: now,
                updated_at: now,
            }],
        }
    }

    #[derive(Default)]
    struct FakeCounts {
        created: Mutex<Vec<NewStockCount>>,
        patches: Mutex<Vec<StockCountPatch>>,
        detail: Option<StockCountDetail>,
        result: Option<CountWrite<()>>,
    }

    impl FakeCounts {
        fn answer(&self) -> CountWrite<StockCountDetail> {
            if let Some(d) = &self.detail {
                return CountWrite::Done(d.clone());
            }
            match self.result.clone().unwrap_or(CountWrite::NotFound) {
                CountWrite::Done(()) => panic!("dùng `detail`"),
                CountWrite::NotFound => CountWrite::NotFound,
                CountWrite::LineNotFound => CountWrite::LineNotFound,
                CountWrite::WrongStatus(s) => CountWrite::WrongStatus(s),
                CountWrite::ScopeRejected(r) => CountWrite::ScopeRejected(r),
                CountWrite::LineRejected(r) => CountWrite::LineRejected(r),
                CountWrite::NoBins => CountWrite::NoBins,
                CountWrite::BinsCounting(b) => CountWrite::BinsCounting(b),
                CountWrite::Uncounted(n) => CountWrite::Uncounted(n),
                CountWrite::Shortfall(s) => CountWrite::Shortfall(s),
            }
        }
    }

    impl StockCountRepo for FakeCounts {
        async fn list(
            &self,
            _: &StockCountFilter,
            _: PageRequest,
        ) -> Result<Paged<StockCountRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<StockCountDetail>, RepoError> {
            Ok(self.detail.clone())
        }
        async fn create(
            &self,
            c: NewStockCount,
            _: &str,
        ) -> Result<CountWrite<StockCountDetail>, RepoError> {
            self.created.lock().unwrap().push(c);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            p: StockCountPatch,
            _: &str,
        ) -> Result<CountWrite<StockCountDetail>, RepoError> {
            self.patches.lock().unwrap().push(p);
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<CountWrite<()>, RepoError> {
            Ok(CountWrite::NotFound)
        }
        async fn start(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<CountWrite<StockCountDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn update_line(
            &self,
            _: Uuid,
            _: Uuid,
            _: CountLinePatch,
            _: Uuid,
            _: &str,
        ) -> Result<CountWrite<StockCountDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn add_line(
            &self,
            _: Uuid,
            _: NewCountLine,
            _: Uuid,
            _: &str,
        ) -> Result<CountWrite<StockCountDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn post(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<CountWrite<StockCountDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn cancel(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<CountWrite<StockCountDetail>, RepoError> {
            Ok(self.answer())
        }
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    #[tokio::test]
    async fn blind_count_hides_book_quantities() {
        let svc = StockCountService::new(FakeCounts {
            detail: Some(sample_detail()),
            ..Default::default()
        });
        let counter = Actor::user(Uuid::now_v7(), [codes::STOCK_COUNT_UPDATE.to_owned()]);
        let poster = Actor::user(Uuid::now_v7(), [codes::STOCK_COUNT_POST.to_owned()]);
        let id = Uuid::now_v7();

        let blind = svc.get(grant(), &counter, id).await.unwrap();
        let line = serde_json::to_value(&blind.lines[0]).unwrap();
        assert_eq!(line["system_qty_base"], json!(null));
        assert_eq!(line["diff_qty_base"], json!(null));
        assert_eq!(line["counted_qty_base"], json!("8"));
        let counted = svc
            .update_line(
                grant(),
                &counter,
                id,
                id,
                serde_json::from_value(json!({"counted_qty_base": "8"})).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(counted.lines[0].system_qty_base, None);

        let full = svc.get(grant(), &poster, id).await.unwrap();
        let line = serde_json::to_value(&full.lines[0]).unwrap();
        assert_eq!(line["system_qty_base"], json!("10"));
        assert_eq!(line["diff_qty_base"], json!("-2"));
    }

    #[tokio::test]
    async fn scope_and_quantities_are_validated() {
        let svc = StockCountService::new(FakeCounts::default());
        let actor = Actor::user(Uuid::now_v7(), []);
        let id = Uuid::now_v7();
        let err = svc
            .create(
                grant(),
                &actor,
                serde_json::from_value(
                    json!({"location_id": id, "storage_bin_id": Uuid::now_v7()}),
                )
                .unwrap(),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), BIN_REQUIRES_ZONE);
        let err = svc
            .update(
                grant(),
                &actor,
                id,
                serde_json::from_value(json!({"zone_id": id})).unwrap(),
            )
            .await
            .unwrap_err();
        assert_eq!(validation(err), SCOPE_REQUIRES_LOCATION);
        for bad in ["-1", "0.0000001"] {
            let err = svc
                .update_line(
                    grant(),
                    &actor,
                    id,
                    id,
                    serde_json::from_value(json!({"counted_qty_base": bad})).unwrap(),
                )
                .await
                .unwrap_err();
            assert_eq!(validation(err), INVALID_COUNTED_QTY, "{bad}");
        }
        // Số đếm 0 hợp lệ (vị trí trống).
        let err = svc
            .update_line(
                grant(),
                &actor,
                id,
                id,
                serde_json::from_value(json!({"counted_qty_base": "0"})).unwrap(),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == COUNT_NOT_FOUND));
        let _ = svc
            .update(
                grant(),
                &actor,
                id,
                serde_json::from_value(json!({"location_id": id})).unwrap(),
            )
            .await;
        let patch = &svc.repo.patches.lock().unwrap()[0];
        assert_eq!(
            patch.scope,
            Some(CountScope {
                location_id: id,
                zone_id: None,
                storage_bin_id: None
            })
        );
    }

    #[tokio::test]
    async fn results_map_to_messages() {
        let with = |result| {
            StockCountService::new(FakeCounts {
                result: Some(result),
                ..Default::default()
            })
        };
        let actor = Actor::user(Uuid::now_v7(), []);
        let id = Uuid::now_v7();
        let err = with(CountWrite::Uncounted(3))
            .post(grant(), &actor, id)
            .await
            .unwrap_err();
        assert_eq!(
            validation(err),
            "Còn 3 dòng chưa nhập số đếm (vị trí trống hãy nhập 0)"
        );
        let err = with(CountWrite::BinsCounting(vec!["K1/NL/A01".into()]))
            .start(grant(), &actor, id)
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m)
                if m == "Không bắt đầu đếm được vì vị trí đang thuộc phiếu kiểm kê khác: K1/NL/A01"),
            "{err:?}"
        );
        let err = with(CountWrite::LineRejected(CountLineRejection::Duplicate(4)))
            .add_line(
                grant(),
                &actor,
                id,
                serde_json::from_value(json!({
                    "lot_id": id, "storage_bin_id": id, "counted_qty_base": "1"
                }))
                .unwrap(),
            )
            .await
            .unwrap_err();
        assert!(validation(err).contains("đã có ở dòng 4"));
        let err = with(CountWrite::WrongStatus(CountStatus::Draft))
            .cancel(
                grant(),
                &actor,
                id,
                CancelStockDocRequest {
                    reason: "sai".into(),
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m.ends_with("phiếu nháp hãy xoá")));
    }
}
