use domain::{
    entities::stock_count::CountStatus,
    permissions::{
        StockCountCreate, StockCountDelete, StockCountPost, StockCountUpdate, StockCountView, codes,
    },
    repositories::stock_count::{
        CountLinePatch, CountLineRejection, CountScanRejection, CountScope, CountScopeRejection,
        CountWrite, NewCountLine, NewCountScan, NewStockCount, StockCountPatch, StockCountRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{
    CANCEL_REASON_REQUIRED, bins_counting_error, listed, package::normalize_package_code,
    shortfall_error,
};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        stock::CancelStockDocRequest,
        stock_count::{
            AddCountLineRequest, CreateStockCountRequest, ScanCountPackageRequest,
            StockCountDetailResponse, StockCountListQuery, StockCountResponse,
            StockCountScanResponse, UpdateCountLineRequest, UpdateStockCountRequest,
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
pub const PACKAGE_NOT_FOUND: &str = "Không tìm thấy thùng";
pub const PACKAGE_VOID: &str = "Thùng đã huỷ, không tính vào số đếm được";
pub const PACKAGE_OTHER_LOT: &str = "Thùng không thuộc lô đã chọn";
pub const LOT_NOT_LISTED: &str =
    "Lô của thùng không có trong danh sách đếm tại vị trí này — hãy thêm lô tìm thấy";
pub const BIN_OUT_OF_SCOPE: &str = "Vị trí nằm ngoài phạm vi của phiếu kiểm kê";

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

fn scan_error(r: CountScanRejection) -> AppError {
    match r {
        CountScanRejection::PackageNotFound => AppError::NotFound(PACKAGE_NOT_FOUND.into()),
        CountScanRejection::PackageVoid => AppError::Validation(PACKAGE_VOID.into()),
        CountScanRejection::PackageOtherLot => AppError::Validation(PACKAGE_OTHER_LOT.into()),
        CountScanRejection::LotNotListed => AppError::Validation(LOT_NOT_LISTED.into()),
        CountScanRejection::AlreadyScanned { by, line_no } => AppError::Conflict(format!(
            "Thùng này đã được {by} quét, đã tính vào dòng {line_no} — bỏ qua"
        )),
        CountScanRejection::ManyBins(n) => AppError::Validation(format!(
            "Lô của thùng có ở {n} vị trí trong phiếu — hãy quét nhãn vị trí trước"
        )),
    }
}

pub const COUNT_LINE_STALE: &str =
    "Dòng này vừa được người khác cập nhật; xem số mới rồi nhập lại để không ghi đè";

fn map_write<T>(written: CountWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        CountWrite::Done(value) => Ok(value),
        CountWrite::NotFound => Err(AppError::NotFound(COUNT_NOT_FOUND.into())),
        CountWrite::LineNotFound => Err(AppError::NotFound(COUNT_LINE_NOT_FOUND.into())),
        CountWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        CountWrite::Stale => Err(AppError::Stale(COUNT_LINE_STALE.into())),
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
        CountWrite::ScanRejected(r) => Err(scan_error(r)),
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
                .update_line(id, line_id, req.revision, patch, user, &actor.audit_id())
                .await?,
            Op::Count,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), count_id = %id, line_id = %line_id, "đã nhập số đếm"
        );
        Ok(StockCountDetailResponse::new(detail, shows_book(actor)))
    }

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
            package_code: req.package_code.as_deref().map(normalize_package_code),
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

    pub async fn scan_package(
        &self,
        _granted: Granted<StockCountUpdate>,
        actor: &Actor,
        id: Uuid,
        req: ScanCountPackageRequest,
    ) -> Result<StockCountScanResponse, AppError> {
        let user = user_id(actor)?;
        let scan = NewCountScan {
            package_code: normalize_package_code(&req.package_code),
            storage_bin_id: req.storage_bin_id,
        };
        let scanned = map_write(
            self.repo
                .scan_package(id, scan, user, &actor.audit_id())
                .await?,
            Op::Count,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), count_id = %id, line_id = %scanned.line_id,
            package_code = %scanned.package_code, "đã quét thùng vào phiếu kiểm kê"
        );
        Ok(StockCountScanResponse::new(scanned, shows_book(actor)))
    }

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
            stock_count::{
                StockCountDetail, StockCountLineRecord, StockCountRecord, StockCountScan,
            },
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
                revision: 1,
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
                CountWrite::Stale => CountWrite::Stale,
                CountWrite::ScopeRejected(r) => CountWrite::ScopeRejected(r),
                CountWrite::LineRejected(r) => CountWrite::LineRejected(r),
                CountWrite::ScanRejected(r) => CountWrite::ScanRejected(r),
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
            _: i32,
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
        async fn scan_package(
            &self,
            _: Uuid,
            s: NewCountScan,
            _: Uuid,
            _: &str,
        ) -> Result<CountWrite<StockCountScan>, RepoError> {
            let detail = match self.answer() {
                CountWrite::Done(d) => d,
                CountWrite::ScanRejected(r) => return Ok(CountWrite::ScanRejected(r)),
                other => panic!("chưa dùng: {other:?}"),
            };
            Ok(CountWrite::Done(StockCountScan {
                line_id: detail.lines[0].id,
                line_no: 1,
                package_code: s.package_code,
                qty_base: "5.000000".parse().unwrap(),
                counted_qty_base: "13.000000".parse().unwrap(),
                detail,
            }))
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
                serde_json::from_value(json!({"revision": 1, "counted_qty_base": "8"})).unwrap(),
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
    async fn scans_normalize_the_code_and_explain_rejections() {
        let counter = Actor::user(Uuid::now_v7(), [codes::STOCK_COUNT_UPDATE.to_owned()]);
        let id = Uuid::now_v7();
        let request = || ScanCountPackageRequest {
            package_code: " l1-p01 ".into(),
            storage_bin_id: None,
        };
        let svc = StockCountService::new(FakeCounts {
            detail: Some(sample_detail()),
            ..Default::default()
        });
        let scanned = svc
            .scan_package(grant(), &counter, id, request())
            .await
            .unwrap();
        let body = serde_json::to_value(&scanned).unwrap();
        assert_eq!(body["package_code"], json!("L1-P01"));
        assert_eq!(body["qty_base"], json!("5"));
        assert_eq!(body["counted_qty_base"], json!("13"));
        assert_eq!(body["count"]["lines"][0]["system_qty_base"], json!(null));

        for (rejection, message) in [
            (
                CountScanRejection::AlreadyScanned {
                    by: "kho".into(),
                    line_no: 2,
                },
                "Thùng này đã được kho quét, đã tính vào dòng 2 — bỏ qua",
            ),
            (CountScanRejection::PackageNotFound, PACKAGE_NOT_FOUND),
            (CountScanRejection::PackageVoid, PACKAGE_VOID),
            (CountScanRejection::PackageOtherLot, PACKAGE_OTHER_LOT),
            (CountScanRejection::LotNotListed, LOT_NOT_LISTED),
            (
                CountScanRejection::ManyBins(2),
                "Lô của thùng có ở 2 vị trí trong phiếu — hãy quét nhãn vị trí trước",
            ),
        ] {
            let svc = StockCountService::new(FakeCounts {
                result: Some(CountWrite::ScanRejected(rejection)),
                ..Default::default()
            });
            let err = svc
                .scan_package(grant(), &counter, id, request())
                .await
                .unwrap_err();
            match err {
                AppError::Conflict(m) | AppError::NotFound(m) | AppError::Validation(m) => {
                    assert_eq!(m, message)
                }
                other => panic!("{other:?}"),
            }
        }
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
                    serde_json::from_value(json!({"revision": 1, "counted_qty_base": bad}))
                        .unwrap(),
                )
                .await
                .unwrap_err();
            assert_eq!(validation(err), INVALID_COUNTED_QTY, "{bad}");
        }
        let err = svc
            .update_line(
                grant(),
                &actor,
                id,
                id,
                serde_json::from_value(json!({"revision": 1, "counted_qty_base": "0"})).unwrap(),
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
