//! Thùng của lô (xem, quét mã, chia lại trước lần in đầu) + in nhãn (ghi nhật ký in).

use std::collections::HashSet;

use domain::{
    entities::package::{LabelKind, MAX_PACKAGES_PER_LINE},
    permissions::{LabelPrint, LotUpdate, StockView},
    repositories::package::{LabelWrite, PackagePlan, PackageRepo, PackageWrite},
};
use uuid::Uuid;

use super::{LOT_NOT_FOUND, listed, receipt::INVALID_PACKAGE_COUNT};
use crate::{
    authz::{Actor, Granted},
    dto::package::{
        PackageResponse, PackageScanResponse, PrintLabelsRequest, PrintLabelsResponse,
        ReplacePackagesRequest, ScanResponse,
    },
    errors::AppError,
    services::master_data::{DecimalLimit, check_decimal, normalize_optional_text},
};

pub const PACKAGE_NOT_FOUND: &str = "Không tìm thấy thùng";
pub const PACKAGE_PLAN_REQUIRED: &str =
    "Gửi đúng một trong hai: count (số thùng chia đều) hoặc quantities (lượng từng thùng)";
pub const INVALID_PACKAGE_QTY: &str =
    "Lượng mỗi thùng phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const PACKAGES_ALREADY_PRINTED: &str = "Đã in nhãn thùng của lô; không chia lại thùng được nữa";
pub const LOT_NOT_RECEIVED: &str = "Lô không còn lượng nhập (phiếu tạo ra lô đã huỷ)";
pub const SCAN_CODE_INVALID: &str = "Mã quét trống hoặc quá dài";
const SCAN_CODE_MAX_CHARS: usize = 160;
pub const CANNOT_SPLIT: &str = "Lượng của lô quá nhỏ để chia thành ngần ấy thùng";
pub const PRINT_USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới in nhãn";
pub const INVALID_LABEL_IDS: &str = "Chọn từ 1 đến 200 nhãn mỗi lần in";
pub const DUPLICATE_LABEL_IDS: &str = "Danh sách in có id trùng nhau";
pub const INVALID_COPIES: &str = "Số bản in mỗi nhãn phải từ 1 đến 100";

/// Số nhãn tối đa mỗi lần in.
const MAX_LABELS: usize = 200;
const MAX_COPIES: i32 = 100;

/// Khớp `packages.qty_base NUMERIC(18, 6)`.
const PACKAGE_QTY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
    int_digits: 12,
    allow_zero: false,
};

/// Mã thùng quét được: trim + viết hoa (máy quét / gõ tay có thể lẫn chữ thường).
pub fn normalize_package_code(code: &str) -> String {
    code.trim().to_ascii_uppercase()
}

fn target_label(kind: LabelKind) -> &'static str {
    match kind {
        LabelKind::Package => "thùng",
        LabelKind::LotStatus => "lô",
        LabelKind::Bin => "vị trí",
    }
}

fn plan(req: ReplacePackagesRequest) -> Result<PackagePlan, AppError> {
    let count_range = 1..=MAX_PACKAGES_PER_LINE;
    match (req.count, req.quantities) {
        (Some(n), None) if count_range.contains(&n) => Ok(PackagePlan::Count(n as u32)),
        (Some(_), None) => Err(AppError::Validation(INVALID_PACKAGE_COUNT.into())),
        (None, Some(qty)) => {
            if qty.is_empty() || qty.len() > MAX_PACKAGES_PER_LINE as usize {
                return Err(AppError::Validation(INVALID_PACKAGE_COUNT.into()));
            }
            qty.into_iter()
                .map(|q| check_decimal(q, PACKAGE_QTY_LIMIT, INVALID_PACKAGE_QTY))
                .collect::<Result<_, _>>()
                .map(PackagePlan::Quantities)
        }
        _ => Err(AppError::Validation(PACKAGE_PLAN_REQUIRED.into())),
    }
}

pub struct PackageService<R: PackageRepo> {
    repo: R,
}

impl<R: PackageRepo> PackageService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    /// `GET /lots/{id}/packages`
    pub async fn list(
        &self,
        _granted: Granted<StockView>,
        lot_id: Uuid,
    ) -> Result<Vec<PackageResponse>, AppError> {
        self.repo
            .list_for_lot(lot_id)
            .await?
            .map(|p| p.into_iter().map(Into::into).collect())
            .ok_or_else(|| AppError::NotFound(LOT_NOT_FOUND.into()))
    }

    /// `GET /packages/{code}` — quét mã thùng.
    pub async fn scan(
        &self,
        _granted: Granted<StockView>,
        code: &str,
    ) -> Result<PackageScanResponse, AppError> {
        let code = normalize_package_code(code);
        if code.is_empty() || code.len() > 60 {
            return Err(AppError::NotFound(PACKAGE_NOT_FOUND.into()));
        }
        self.repo
            .scan(&code)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(PACKAGE_NOT_FOUND.into()))
    }

    /// `GET /scan/{code}` — nhận diện mã quét được trên nhãn: thùng → lô → vị trí → hàng.
    pub async fn resolve(
        &self,
        _granted: Granted<StockView>,
        code: &str,
    ) -> Result<ScanResponse, AppError> {
        let code = normalize_package_code(code);
        let not_found = || AppError::NotFound(format!("Không nhận ra mã {code}"));
        if code.is_empty() || code.chars().count() > SCAN_CODE_MAX_CHARS {
            return Err(AppError::NotFound(SCAN_CODE_INVALID.into()));
        }
        let target = self.repo.resolve(&code).await?.ok_or_else(not_found)?;
        Ok(ScanResponse::new(code, target))
    }

    /// `PUT /lots/{id}/packages` — chia lại thùng, chỉ trước lần in nhãn thùng đầu tiên.
    pub async fn replace(
        &self,
        _granted: Granted<LotUpdate>,
        actor: &Actor,
        lot_id: Uuid,
        req: ReplacePackagesRequest,
    ) -> Result<Vec<PackageResponse>, AppError> {
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(PRINT_USER_REQUIRED.into()))?;
        let plan = plan(req)?;
        let packages = match self
            .repo
            .replace(lot_id, plan, user_id, &actor.audit_id())
            .await?
        {
            PackageWrite::Done(p) => p,
            PackageWrite::NotFound => return Err(AppError::NotFound(LOT_NOT_FOUND.into())),
            PackageWrite::AlreadyPrinted => {
                return Err(AppError::Conflict(PACKAGES_ALREADY_PRINTED.into()));
            }
            PackageWrite::NotReceived => return Err(AppError::Conflict(LOT_NOT_RECEIVED.into())),
            PackageWrite::TotalMismatch { expected } => {
                return Err(AppError::Validation(format!(
                    "Tổng lượng các thùng phải bằng lượng đã nhận của lô ({expected})"
                )));
            }
            PackageWrite::CannotSplit => return Err(AppError::Validation(CANNOT_SPLIT.into())),
        };
        tracing::info!(
            actor = %actor.audit_id(), lot_id = %lot_id, packages = packages.len(),
            "đã chia lại thùng của lô"
        );
        Ok(packages.into_iter().map(Into::into).collect())
    }

    /// `POST /labels/print` — ghi nhật ký in rồi trả dữ liệu nhãn.
    pub async fn print(
        &self,
        _granted: Granted<LabelPrint>,
        actor: &Actor,
        req: PrintLabelsRequest,
    ) -> Result<PrintLabelsResponse, AppError> {
        let user_id = actor
            .user_id()
            .ok_or_else(|| AppError::Forbidden(PRINT_USER_REQUIRED.into()))?;
        if req.ids.is_empty() || req.ids.len() > MAX_LABELS {
            return Err(AppError::Validation(INVALID_LABEL_IDS.into()));
        }
        if req.ids.iter().collect::<HashSet<_>>().len() != req.ids.len() {
            return Err(AppError::Validation(DUPLICATE_LABEL_IDS.into()));
        }
        let copies = req.copies.unwrap_or(1);
        if !(1..=MAX_COPIES).contains(&copies) {
            return Err(AppError::Validation(INVALID_COPIES.into()));
        }
        let reason = req.reason.as_deref().and_then(normalize_optional_text);
        let labels = match self
            .repo
            .print(req.kind, &req.ids, copies, reason, user_id)
            .await?
        {
            LabelWrite::Done(labels) => labels,
            LabelWrite::NotFound(ids) => {
                return Err(AppError::NotFound(format!(
                    "Không tìm thấy {}: {}",
                    target_label(req.kind),
                    listed(ids.iter().map(Uuid::to_string).collect())
                )));
            }
            LabelWrite::PackagesVoid(codes) => {
                return Err(AppError::Conflict(format!(
                    "Thùng đã huỷ, không in nhãn được: {}",
                    listed(codes)
                )));
            }
            LabelWrite::ReasonRequired(names) => {
                return Err(AppError::Validation(format!(
                    "Nhãn đã in trước đó, in lại phải ghi lý do: {}",
                    listed(names)
                )));
            }
        };
        let reprints = labels.iter().filter(|l| l.is_reprint).count();
        tracing::info!(
            actor = %actor.audit_id(), kind = req.kind.as_str(), labels = labels.len(), reprints,
            copies, "đã in nhãn"
        );
        Ok(PrintLabelsResponse {
            kind: req.kind,
            copies,
            labels: labels.into_iter().map(Into::into).collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::package::{PackageRecord, PackageScan, PrintedLabel},
        repositories::RepoError,
    };
    use serde_json::json;

    use super::*;

    /// `(loại nhãn, id, số bản, lý do)` của một lần gọi in.
    type PrintCall = (LabelKind, Vec<Uuid>, i32, Option<String>);

    #[derive(Default)]
    struct FakePackages {
        plans: Mutex<Vec<PackagePlan>>,
        prints: Mutex<Vec<PrintCall>>,
        codes: Mutex<Vec<String>>,
        replace_result: Option<PackageWrite<()>>,
        print_result: Option<LabelWrite<()>>,
    }

    impl PackageRepo for FakePackages {
        async fn list_for_lot(&self, _: Uuid) -> Result<Option<Vec<PackageRecord>>, RepoError> {
            Ok(None)
        }
        async fn scan(&self, code: &str) -> Result<Option<PackageScan>, RepoError> {
            self.codes.lock().unwrap().push(code.to_owned());
            Ok(None)
        }
        async fn resolve(
            &self,
            code: &str,
        ) -> Result<Option<domain::entities::package::ScanTarget>, RepoError> {
            self.codes.lock().unwrap().push(code.to_owned());
            Ok(None)
        }
        async fn replace(
            &self,
            _: Uuid,
            plan: PackagePlan,
            _: Uuid,
            _: &str,
        ) -> Result<PackageWrite<Vec<PackageRecord>>, RepoError> {
            self.plans.lock().unwrap().push(plan);
            Ok(
                match self
                    .replace_result
                    .clone()
                    .unwrap_or(PackageWrite::NotFound)
                {
                    PackageWrite::Done(()) => PackageWrite::Done(vec![]),
                    PackageWrite::NotFound => PackageWrite::NotFound,
                    PackageWrite::AlreadyPrinted => PackageWrite::AlreadyPrinted,
                    PackageWrite::NotReceived => PackageWrite::NotReceived,
                    PackageWrite::TotalMismatch { expected } => {
                        PackageWrite::TotalMismatch { expected }
                    }
                    PackageWrite::CannotSplit => PackageWrite::CannotSplit,
                },
            )
        }
        async fn print(
            &self,
            kind: LabelKind,
            ids: &[Uuid],
            copies: i32,
            reason: Option<String>,
            _: Uuid,
        ) -> Result<LabelWrite<Vec<PrintedLabel>>, RepoError> {
            self.prints
                .lock()
                .unwrap()
                .push((kind, ids.to_vec(), copies, reason));
            Ok(
                match self.print_result.clone().unwrap_or(LabelWrite::Done(())) {
                    LabelWrite::Done(()) => LabelWrite::Done(vec![]),
                    LabelWrite::NotFound(ids) => LabelWrite::NotFound(ids),
                    LabelWrite::PackagesVoid(c) => LabelWrite::PackagesVoid(c),
                    LabelWrite::ReasonRequired(n) => LabelWrite::ReasonRequired(n),
                },
            )
        }
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    fn print_req(body: serde_json::Value) -> PrintLabelsRequest {
        serde_json::from_value(body).unwrap()
    }

    #[tokio::test]
    async fn replace_needs_exactly_one_valid_plan() {
        let svc = PackageService::new(FakePackages::default());
        let actor = user();
        let lot = Uuid::now_v7();
        let req = |v: serde_json::Value| serde_json::from_value(v).unwrap();
        for (body, message) in [
            (json!({}), PACKAGE_PLAN_REQUIRED),
            (
                json!({"count": 2, "quantities": ["1"]}),
                PACKAGE_PLAN_REQUIRED,
            ),
            (json!({"count": 0}), INVALID_PACKAGE_COUNT),
            (json!({"count": 1001}), INVALID_PACKAGE_COUNT),
            (json!({"quantities": []}), INVALID_PACKAGE_COUNT),
            (json!({"quantities": ["1", "0"]}), INVALID_PACKAGE_QTY),
            (json!({"quantities": ["0.0000001"]}), INVALID_PACKAGE_QTY),
        ] {
            let err = svc
                .replace(grant(), &actor, lot, req(body.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{body}");
        }
        assert!(svc.repo.plans.lock().unwrap().is_empty());

        let err = svc
            .replace(grant(), &actor, lot, req(json!({"count": 4})))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == LOT_NOT_FOUND));
        let _ = svc
            .replace(
                grant(),
                &actor,
                lot,
                req(json!({"quantities": ["25.50", "24.5"]})),
            )
            .await;
        assert_eq!(
            *svc.repo.plans.lock().unwrap(),
            [
                PackagePlan::Count(4),
                PackagePlan::Quantities(vec!["25.5".parse().unwrap(), "24.5".parse().unwrap()])
            ]
        );

        let with = |r| {
            PackageService::new(FakePackages {
                replace_result: Some(r),
                ..Default::default()
            })
        };
        let err = with(PackageWrite::AlreadyPrinted)
            .replace(grant(), &actor, lot, req(json!({"count": 2})))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m == PACKAGES_ALREADY_PRINTED));
        let err = with(PackageWrite::TotalMismatch {
            expected: "100".parse().unwrap(),
        })
        .replace(grant(), &actor, lot, req(json!({"quantities": ["1"]})))
        .await
        .unwrap_err();
        assert!(validation(err).ends_with("(100)"));
    }

    #[tokio::test]
    async fn print_checks_ids_copies_and_maps_results() {
        let svc = PackageService::new(FakePackages::default());
        let actor = user();
        let id = Uuid::now_v7();
        let err = svc
            .print(
                grant(),
                &Actor::System,
                print_req(json!({"kind": "BIN", "ids": [id]})),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Forbidden(_)));
        let many: Vec<Uuid> = (0..=MAX_LABELS).map(|_| Uuid::now_v7()).collect();
        for (body, message) in [
            (json!({"kind": "BIN", "ids": []}), INVALID_LABEL_IDS),
            (json!({"kind": "BIN", "ids": many}), INVALID_LABEL_IDS),
            (json!({"kind": "BIN", "ids": [id, id]}), DUPLICATE_LABEL_IDS),
            (
                json!({"kind": "BIN", "ids": [id], "copies": 0}),
                INVALID_COPIES,
            ),
            (
                json!({"kind": "BIN", "ids": [id], "copies": 101}),
                INVALID_COPIES,
            ),
        ] {
            let err = svc
                .print(grant(), &actor, print_req(body.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{body}");
        }
        let ok = svc
            .print(
                grant(),
                &actor,
                print_req(json!({"kind": "PACKAGE", "ids": [id], "reason": "  "})),
            )
            .await
            .unwrap();
        assert_eq!(ok.copies, 1);
        assert_eq!(
            *svc.repo.prints.lock().unwrap(),
            [(LabelKind::Package, vec![id], 1, None)]
        );

        let with = |r| {
            PackageService::new(FakePackages {
                print_result: Some(r),
                ..Default::default()
            })
        };
        let req = || print_req(json!({"kind": "PACKAGE", "ids": [id]}));
        let err = with(LabelWrite::ReasonRequired(vec![
            "LOT1-001".into(),
            "LOT1-002".into(),
        ]))
        .print(grant(), &actor, req())
        .await
        .unwrap_err();
        assert_eq!(
            validation(err),
            "Nhãn đã in trước đó, in lại phải ghi lý do: LOT1-001; LOT1-002"
        );
        let err = with(LabelWrite::PackagesVoid(vec!["LOT1-003".into()]))
            .print(grant(), &actor, req())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::Conflict(m) if m.ends_with("LOT1-003")));
        let err = with(LabelWrite::NotFound(vec![id]))
            .print(grant(), &actor, req())
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == format!("Không tìm thấy thùng: {id}")));
    }

    #[tokio::test]
    async fn scan_normalizes_the_code() {
        let svc = PackageService::new(FakePackages::default());
        let err = svc.scan(grant(), "  lot2611-0001-002 ").await.unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == PACKAGE_NOT_FOUND));
        assert_eq!(*svc.repo.codes.lock().unwrap(), ["LOT2611-0001-002"]);
        assert!(svc.scan(grant(), "   ").await.is_err());
        assert_eq!(svc.repo.codes.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn resolve_normalizes_and_reports_unknown_code() {
        let svc = PackageService::new(FakePackages::default());
        let err = svc.resolve(grant(), " kho1/a/01 ").await.unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == "Không nhận ra mã KHO1/A/01"));
        assert_eq!(*svc.repo.codes.lock().unwrap(), ["KHO1/A/01"]);
        let err = svc.resolve(grant(), "  ").await.unwrap_err();
        assert!(matches!(err, AppError::NotFound(m) if m == SCAN_CODE_INVALID));
        assert_eq!(svc.repo.codes.lock().unwrap().len(), 1);
    }
}
