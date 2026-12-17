use chrono::NaiveDate;
use domain::{
    entities::{currency::Currency, vendor_payment::PaymentStatus},
    permissions::{
        VendorPaymentApprove, VendorPaymentCreate, VendorPaymentDelete, VendorPaymentUpdate,
        VendorPaymentView,
    },
    repositories::vendor_payment::{
        AllocationRejection, NewAllocation, NewVendorPayment, PaymentWrite, VendorPaymentPatch,
        VendorPaymentRepo,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::vendor_invoice::{INVOICE_NOT_FOUND, status_label as invoice_status_label};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        vendor_payment::{
            AllocationRequest, AllocationsRequest, CreateVendorPaymentRequest,
            InvoicePaymentResponse, PaymentReasonRequest, PaymentRevisionRequest,
            UpdateVendorPaymentRequest, VendorPaymentDetailResponse, VendorPaymentListQuery,
            VendorPaymentResponse,
        },
    },
    errors::{AppError, VND_RATE_MUST_BE_ONE},
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text},
        purchasing::purchase_order::{
            INVALID_EXCHANGE_RATE, MONEY_LIMIT, RATE_LIMIT, USD_RATE_REQUIRED, VENDOR_NOT_FOUND,
        },
        stock::{check_date_range, today_vn},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const PAYMENT_NOT_FOUND: &str = "Không tìm thấy phiếu chi";
pub const PAYMENT_STALE: &str =
    "Phiếu chi đã được người khác thay đổi; tải lại để xem bản mới nhất rồi làm lại";
pub const PAYMENT_USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, gửi duyệt, duyệt hoặc huỷ phiếu chi";
pub const PAYMENT_DATE_IN_FUTURE: &str = "Ngày chi không được sau hôm nay";
pub const INVALID_AMOUNT: &str =
    "Số tiền chi phải lớn hơn 0, tối đa 13 chữ số phần nguyên và 2 chữ số thập phân";
pub const INVALID_ALLOCATION: &str =
    "Số tiền phân bổ phải lớn hơn 0, tối đa 13 chữ số phần nguyên và 2 chữ số thập phân";
pub const TOO_MANY_ALLOCATIONS: &str = "Tối đa 500 hoá đơn mỗi lần phân bổ";
pub const ALLOCATIONS_REQUIRED: &str = "Vui lòng chọn ít nhất một hoá đơn để phân bổ";
pub const PAYMENT_CURRENCY_LOCKED: &str = "Phiếu chi đã phân bổ vào hoá đơn nên không đổi được loại tiền; bỏ hết phân bổ trước rồi đổi lại";
pub const PAYMENT_SELF_APPROVAL: &str =
    "Người duyệt phải khác người lập và người gửi duyệt phiếu chi";
pub const PAYMENT_REASON_REQUIRED: &str = "Vui lòng nhập lý do (tối đa 500 ký tự)";

const AMOUNT_LIMIT: DecimalLimit = DecimalLimit {
    allow_zero: false,
    ..MONEY_LIMIT
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Create,
    Update,
    Delete,
    Allocate,
    AddAllocations,
    Submit,
    Approve,
    Reject,
    Cancel,
}

fn status_label(status: PaymentStatus) -> &'static str {
    match status {
        PaymentStatus::Draft => "nháp",
        PaymentStatus::PendingApproval => "chờ duyệt",
        PaymentStatus::Posted => "đã chi",
        PaymentStatus::Cancelled => "đã huỷ",
    }
}

fn wrong_status(op: Op, status: PaymentStatus) -> AppError {
    let rule = match op {
        Op::Create | Op::Update => "Chỉ sửa được phiếu chi nháp",
        Op::Delete => "Chỉ xoá được phiếu chi nháp",
        Op::Allocate => "Chỉ thay được phân bổ của phiếu chi nháp",
        Op::AddAllocations => "Chỉ phân bổ thêm được phần trả trước của phiếu đã chi",
        Op::Submit => "Chỉ gửi duyệt được phiếu chi nháp",
        Op::Approve | Op::Reject => "Chỉ duyệt / trả lại được phiếu chi đang chờ duyệt",
        Op::Cancel => "Chỉ huỷ được phiếu đã chi",
    };
    AppError::Conflict(format!(
        "{rule} (phiếu đang ở trạng thái {})",
        status_label(status)
    ))
}

fn rejection_reason(r: &AllocationRejection) -> String {
    match r {
        AllocationRejection::InvoiceNotFound => "hoá đơn không tồn tại".into(),
        AllocationRejection::Duplicate { invoice_number } => {
            format!("hoá đơn {invoice_number} bị chọn nhiều lần")
        }
        AllocationRejection::NotPosted {
            invoice_number,
            status,
        } => format!(
            "hoá đơn {invoice_number} đang ở trạng thái {}, chỉ trả cho hoá đơn đã ghi sổ",
            invoice_status_label(*status)
        ),
        AllocationRejection::OtherVendor { invoice_number } => {
            format!("hoá đơn {invoice_number} của nhà cung cấp khác")
        }
        AllocationRejection::CurrencyMismatch {
            invoice_number,
            currency,
        } => format!(
            "hoá đơn {invoice_number} dùng tiền {}, khác loại tiền của phiếu chi",
            currency.as_str()
        ),
        AllocationRejection::OverOutstanding {
            invoice_number,
            outstanding,
        } => format!("vượt số còn nợ của hoá đơn {invoice_number} (còn {outstanding})"),
    }
}

fn rejections(op: Op, rejected: &[(i32, AllocationRejection)]) -> AppError {
    let reasons = rejected
        .iter()
        .map(|(no, r)| match no {
            0 => rejection_reason(r),
            no => format!("Dòng {no}: {}", rejection_reason(r)),
        })
        .collect::<Vec<_>>()
        .join("; ");
    match op {
        Op::Submit => AppError::Conflict(format!("Chưa gửi duyệt được: {reasons}")),
        Op::Approve => AppError::Conflict(format!("Chưa duyệt được: {reasons}")),
        _ => AppError::Validation(reasons),
    }
}

fn map_write<T>(written: PaymentWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        PaymentWrite::Done(value) => Ok(value),
        PaymentWrite::NotFound => Err(AppError::NotFound(PAYMENT_NOT_FOUND.into())),
        PaymentWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        PaymentWrite::Stale => Err(AppError::Stale(PAYMENT_STALE.into())),
        PaymentWrite::VendorNotFound => Err(AppError::Validation(VENDOR_NOT_FOUND.into())),
        PaymentWrite::ExchangeRateRequired => Err(AppError::Validation(USD_RATE_REQUIRED.into())),
        PaymentWrite::CurrencyLocked => Err(AppError::Conflict(PAYMENT_CURRENCY_LOCKED.into())),
        PaymentWrite::AmountBelowAllocated { allocated } => Err(AppError::Validation(format!(
            "Số tiền chi nhỏ hơn số đã phân bổ vào hoá đơn ({allocated}); bớt phân bổ trước"
        ))),
        PaymentWrite::AllocationsExceedAmount {
            requested,
            available,
        } => Err(AppError::Validation(format!(
            "Tổng phân bổ ({requested}) vượt số tiền còn phân bổ được của phiếu chi ({available})"
        ))),
        PaymentWrite::AllocationsRejected(rejected) => Err(rejections(op, &rejected)),
        PaymentWrite::SelfApproval => Err(AppError::Forbidden(PAYMENT_SELF_APPROVAL.into())),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(PAYMENT_USER_REQUIRED.into()))
}

fn rate(value: Option<Decimal>) -> Result<Option<Decimal>, AppError> {
    value
        .map(|r| check_decimal(r, RATE_LIMIT, INVALID_EXCHANGE_RATE))
        .transpose()
}

fn check_payment_date(date: NaiveDate) -> Result<NaiveDate, AppError> {
    if date > today_vn() {
        return Err(AppError::Validation(PAYMENT_DATE_IN_FUTURE.into()));
    }
    Ok(date)
}

fn check_rate(currency: Option<Currency>, rate: Option<Decimal>) -> Result<(), AppError> {
    match (currency, rate) {
        (Some(Currency::Vnd), Some(r)) if r != Decimal::ONE => {
            Err(AppError::Validation(VND_RATE_MUST_BE_ONE.into()))
        }
        (Some(Currency::Usd), None) => Err(AppError::Validation(USD_RATE_REQUIRED.into())),
        _ => Ok(()),
    }
}

fn reason(text: &str) -> Result<String, AppError> {
    normalize_optional_text(text)
        .ok_or_else(|| AppError::Validation(PAYMENT_REASON_REQUIRED.into()))
}

fn allocations(lines: Vec<AllocationRequest>) -> Result<Vec<NewAllocation>, AppError> {
    if lines.len() > MAX_LINES_PER_REQUEST {
        return Err(AppError::Validation(TOO_MANY_ALLOCATIONS.into()));
    }
    (1..)
        .zip(lines)
        .map(|(no, l): (usize, _)| {
            Ok(NewAllocation {
                invoice_id: l.invoice_id,
                amount: check_decimal(
                    l.amount,
                    AMOUNT_LIMIT,
                    &format!("Dòng {no}: {INVALID_ALLOCATION}"),
                )?,
            })
        })
        .collect()
}

pub struct VendorPaymentService<R: VendorPaymentRepo> {
    repo: R,
}

impl<R: VendorPaymentRepo> VendorPaymentService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<VendorPaymentView>,
        query: VendorPaymentListQuery,
    ) -> Result<Page<VendorPaymentResponse>, AppError> {
        check_date_range(query.date_from, query.date_to)?;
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
        _granted: Granted<VendorPaymentView>,
        id: Uuid,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(PAYMENT_NOT_FOUND.into()))
    }

    pub async fn for_invoice(
        &self,
        _granted: Granted<VendorPaymentView>,
        invoice_id: Uuid,
    ) -> Result<Vec<InvoicePaymentResponse>, AppError> {
        self.repo
            .for_invoice(invoice_id)
            .await?
            .map(|payments| payments.into_iter().map(Into::into).collect())
            .ok_or_else(|| AppError::NotFound(INVOICE_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<VendorPaymentCreate>,
        actor: &Actor,
        req: CreateVendorPaymentRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        let currency = req.currency.unwrap_or(Currency::Vnd);
        let exchange_rate = rate(req.exchange_rate)?;
        check_rate(Some(currency), exchange_rate)?;
        let payment = NewVendorPayment {
            vendor_id: req.vendor_id,
            payment_date: check_payment_date(req.payment_date)?,
            method: req.method,
            reference_no: req
                .reference_no
                .as_deref()
                .and_then(normalize_optional_text),
            currency,
            exchange_rate: exchange_rate.unwrap_or(Decimal::ONE),
            amount: check_decimal(req.amount, AMOUNT_LIMIT, INVALID_AMOUNT)?,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
            allocations: allocations(req.allocations)?,
        };
        let detail = map_write(
            self.repo.create(payment, &actor.audit_id()).await?,
            Op::Create,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), payment_id = %detail.payment.id,
            payment_number = %detail.payment.payment_number,
            allocations = detail.allocations.len(),
            "đã lập phiếu chi"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<VendorPaymentUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateVendorPaymentRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let exchange_rate = rate(req.exchange_rate)?;
        check_rate(req.currency, exchange_rate)?;
        let patch = VendorPaymentPatch {
            payment_date: req.payment_date.map(check_payment_date).transpose()?,
            method: req.method,
            reference_no: req.reference_no.as_deref().map(normalize_optional_text),
            currency: req.currency,
            exchange_rate,
            amount: req
                .amount
                .map(|a| check_decimal(a, AMOUNT_LIMIT, INVALID_AMOUNT))
                .transpose()?,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update(id, req.revision, patch, &actor.audit_id())
                .await?,
            Op::Update,
        )?;
        tracing::info!(actor = %actor.audit_id(), payment_id = %id, "đã sửa phiếu chi");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<VendorPaymentDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), payment_id = %id, "đã xoá phiếu chi nháp");
        Ok(())
    }

    pub async fn replace_allocations(
        &self,
        _granted: Granted<VendorPaymentUpdate>,
        actor: &Actor,
        id: Uuid,
        req: AllocationsRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let lines = allocations(req.allocations)?;
        let detail = map_write(
            self.repo
                .replace_allocations(id, req.revision, lines, &actor.audit_id())
                .await?,
            Op::Allocate,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), payment_id = %id,
            allocations = detail.allocations.len(),
            "đã thay phân bổ phiếu chi"
        );
        Ok(detail.into())
    }

    pub async fn add_allocations(
        &self,
        _granted: Granted<VendorPaymentUpdate>,
        actor: &Actor,
        id: Uuid,
        req: AllocationsRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let lines = allocations(req.allocations)?;
        if lines.is_empty() {
            return Err(AppError::Validation(ALLOCATIONS_REQUIRED.into()));
        }
        let added = lines.len();
        let detail = map_write(
            self.repo
                .add_allocations(id, req.revision, lines, &actor.audit_id())
                .await?,
            Op::AddAllocations,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), payment_id = %id, added,
            "đã phân bổ thêm khoản trả trước"
        );
        Ok(detail.into())
    }

    pub async fn submit(
        &self,
        _granted: Granted<VendorPaymentUpdate>,
        actor: &Actor,
        id: Uuid,
        req: PaymentRevisionRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .submit(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Submit,
        )?;
        tracing::info!(actor = %actor.audit_id(), payment_id = %id, "đã gửi duyệt phiếu chi");
        Ok(detail.into())
    }

    pub async fn approve(
        &self,
        _granted: Granted<VendorPaymentApprove>,
        actor: &Actor,
        id: Uuid,
        req: PaymentRevisionRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .approve(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Approve,
        )?;
        tracing::info!(actor = %actor.audit_id(), payment_id = %id, "đã duyệt phiếu chi");
        Ok(detail.into())
    }

    pub async fn reject(
        &self,
        _granted: Granted<VendorPaymentApprove>,
        actor: &Actor,
        id: Uuid,
        req: PaymentReasonRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .reject(id, user, reason, &actor.audit_id())
                .await?,
            Op::Reject,
        )?;
        tracing::info!(actor = %actor.audit_id(), payment_id = %id, "đã trả lại phiếu chi");
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<VendorPaymentApprove>,
        actor: &Actor,
        id: Uuid,
        req: PaymentReasonRequest,
    ) -> Result<VendorPaymentDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), payment_id = %id, "đã huỷ phiếu chi");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            vendor_invoice::InvoiceStatus,
            vendor_payment::{
                InvoicePayment, PaymentMethod, VendorPaymentDetail, VendorPaymentRecord,
            },
        },
        pagination::{PageRequest, Paged},
        repositories::{RepoError, vendor_payment::VendorPaymentFilter},
    };
    use serde_json::{Value, json};

    use super::*;

    #[derive(Default)]
    struct FakePayments {
        outcome: Option<PaymentWrite<()>>,
        created: Mutex<Vec<NewVendorPayment>>,
        patches: Mutex<Vec<(i32, VendorPaymentPatch)>>,
        allocated: Mutex<Vec<(i32, Vec<NewAllocation>)>>,
        reasons: Mutex<Vec<String>>,
    }

    impl FakePayments {
        fn answer<T>(&self) -> PaymentWrite<T> {
            match self.outcome.clone().unwrap_or(PaymentWrite::NotFound) {
                PaymentWrite::Done(()) => panic!("fake không dựng chi tiết phiếu chi"),
                PaymentWrite::NotFound => PaymentWrite::NotFound,
                PaymentWrite::WrongStatus(s) => PaymentWrite::WrongStatus(s),
                PaymentWrite::Stale => PaymentWrite::Stale,
                PaymentWrite::VendorNotFound => PaymentWrite::VendorNotFound,
                PaymentWrite::ExchangeRateRequired => PaymentWrite::ExchangeRateRequired,
                PaymentWrite::CurrencyLocked => PaymentWrite::CurrencyLocked,
                PaymentWrite::AmountBelowAllocated { allocated } => {
                    PaymentWrite::AmountBelowAllocated { allocated }
                }
                PaymentWrite::AllocationsExceedAmount {
                    requested,
                    available,
                } => PaymentWrite::AllocationsExceedAmount {
                    requested,
                    available,
                },
                PaymentWrite::AllocationsRejected(r) => PaymentWrite::AllocationsRejected(r),
                PaymentWrite::SelfApproval => PaymentWrite::SelfApproval,
            }
        }
    }

    type Written = Result<PaymentWrite<VendorPaymentDetail>, RepoError>;

    impl VendorPaymentRepo for FakePayments {
        async fn list(
            &self,
            _: &VendorPaymentFilter,
            _: PageRequest,
        ) -> Result<Paged<VendorPaymentRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<VendorPaymentDetail>, RepoError> {
            Ok(None)
        }
        async fn for_invoice(&self, _: Uuid) -> Result<Option<Vec<InvoicePayment>>, RepoError> {
            Ok(None)
        }
        async fn create(&self, payment: NewVendorPayment, _: &str) -> Written {
            self.created.lock().unwrap().push(payment);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            revision: i32,
            patch: VendorPaymentPatch,
            _: &str,
        ) -> Written {
            self.patches.lock().unwrap().push((revision, patch));
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<PaymentWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn replace_allocations(
            &self,
            _: Uuid,
            revision: i32,
            allocations: Vec<NewAllocation>,
            _: &str,
        ) -> Written {
            self.allocated.lock().unwrap().push((revision, allocations));
            Ok(self.answer())
        }
        async fn add_allocations(
            &self,
            _: Uuid,
            revision: i32,
            allocations: Vec<NewAllocation>,
            _: &str,
        ) -> Written {
            self.allocated.lock().unwrap().push((revision, allocations));
            Ok(self.answer())
        }
        async fn submit(&self, _: Uuid, _: i32, _: Uuid, _: &str) -> Written {
            Ok(self.answer())
        }
        async fn approve(&self, _: Uuid, _: i32, _: Uuid, _: &str) -> Written {
            Ok(self.answer())
        }
        async fn reject(&self, _: Uuid, _: Uuid, reason: String, _: &str) -> Written {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
        async fn cancel(&self, _: Uuid, _: Uuid, reason: String, _: &str) -> Written {
            self.reasons.lock().unwrap().push(reason);
            Ok(self.answer())
        }
    }

    fn service(outcome: PaymentWrite<()>) -> VendorPaymentService<FakePayments> {
        VendorPaymentService::new(FakePayments {
            outcome: Some(outcome),
            ..Default::default()
        })
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn create_req(extra: Value) -> CreateVendorPaymentRequest {
        let mut base = json!({
            "vendor_id": Uuid::now_v7(), "payment_date": today_vn(),
            "method": "BANK_TRANSFER", "amount": "1000000"
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    fn revision() -> PaymentRevisionRequest {
        PaymentRevisionRequest { revision: 1 }
    }

    #[tokio::test]
    async fn create_normalizes_and_defaults_to_vnd() {
        let svc = service(PaymentWrite::NotFound);
        let actor = user();
        let invoice = Uuid::now_v7();
        let err = svc
            .create(
                grant(),
                &actor,
                create_req(json!({
                    "reference_no": "  UNC-01 ", "notes": "   ",
                    "allocations": [{"invoice_id": invoice, "amount": "250000.50"}]
                })),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::NotFound(_)));
        let created = svc.repo.created.lock().unwrap();
        let p = &created[0];
        assert_eq!(p.currency, Currency::Vnd);
        assert_eq!(p.exchange_rate, Decimal::ONE);
        assert_eq!(p.method, PaymentMethod::BankTransfer);
        assert_eq!(p.reference_no.as_deref(), Some("UNC-01"));
        assert_eq!(p.notes, None);
        assert_eq!(Some(p.created_by), actor.user_id());
        assert_eq!(p.allocations[0].invoice_id, invoice);
        assert_eq!(p.allocations[0].amount.to_string(), "250000.5");
    }

    #[tokio::test]
    async fn create_rejects_bad_input() {
        let svc = service(PaymentWrite::NotFound);
        let actor = user();
        let tomorrow = today_vn().succ_opt().unwrap();
        for (body, message) in [
            (json!({"amount": "0"}), INVALID_AMOUNT),
            (json!({"amount": "1.005"}), INVALID_AMOUNT),
            (json!({"payment_date": tomorrow}), PAYMENT_DATE_IN_FUTURE),
            (json!({"currency": "USD"}), USD_RATE_REQUIRED),
            (json!({"exchange_rate": "2"}), VND_RATE_MUST_BE_ONE),
        ] {
            let err = svc
                .create(grant(), &actor, create_req(body))
                .await
                .unwrap_err();
            assert!(
                matches!(&err, AppError::Validation(m) if m == message),
                "{err:?}"
            );
        }
        let err = svc
            .create(
                grant(),
                &actor,
                create_req(json!({"allocations": [
                    {"invoice_id": Uuid::now_v7(), "amount": "1"},
                    {"invoice_id": Uuid::now_v7(), "amount": "-1"}
                ]})),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m.starts_with("Dòng 2: ")));
        let err = svc
            .create(grant(), &Actor::System, create_req(json!({})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == PAYMENT_USER_REQUIRED));
        assert!(svc.repo.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn update_needs_a_change_and_passes_revision() {
        let svc = service(PaymentWrite::Stale);
        let id = Uuid::now_v7();
        let req = |v: Value| serde_json::from_value::<UpdateVendorPaymentRequest>(v).unwrap();
        let err = svc
            .update(grant(), &user(), id, req(json!({"revision": 4})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE));
        let err = svc
            .update(
                grant(),
                &user(),
                id,
                req(json!({"revision": 4, "reference_no": " ", "amount": "5"})),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Stale(m) if m == PAYMENT_STALE));
        let patches = svc.repo.patches.lock().unwrap();
        assert_eq!(patches[0].0, 4);
        assert_eq!(patches[0].1.reference_no, Some(None));
        assert!(
            serde_json::from_value::<UpdateVendorPaymentRequest>(json!({"amount": "5"})).is_err()
        );
    }

    #[tokio::test]
    async fn allocations_are_checked_and_mapped_by_operation() {
        let line = json!({"invoice_id": Uuid::now_v7(), "amount": "10"});
        let req = |lines: Value| {
            serde_json::from_value::<AllocationsRequest>(json!({
                "revision": 2, "allocations": lines
            }))
            .unwrap()
        };
        let over = PaymentWrite::AllocationsRejected(vec![(
            1,
            AllocationRejection::OverOutstanding {
                invoice_number: "VI2612-0001".into(),
                outstanding: Decimal::from(7),
            },
        )]);
        let svc = service(over.clone());
        let err = svc
            .add_allocations(grant(), &user(), Uuid::now_v7(), req(json!([])))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == ALLOCATIONS_REQUIRED));
        let err = svc
            .replace_allocations(grant(), &user(), Uuid::now_v7(), req(json!([line])))
            .await
            .unwrap_err();
        assert!(
            matches!(&err, AppError::Validation(m)
                if m == "Dòng 1: vượt số còn nợ của hoá đơn VI2612-0001 (còn 7)"),
            "{err:?}"
        );
        assert_eq!(svc.repo.allocated.lock().unwrap()[0].0, 2);
        let err = svc
            .approve(grant(), &user(), Uuid::now_v7(), revision())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m.starts_with("Chưa duyệt được: ")));
    }

    #[tokio::test]
    async fn outcomes_map_to_the_right_errors() {
        let id = Uuid::now_v7();
        let err = service(PaymentWrite::SelfApproval)
            .approve(grant(), &user(), id, revision())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == PAYMENT_SELF_APPROVAL));
        let err = service(PaymentWrite::WrongStatus(PaymentStatus::Posted))
            .submit(grant(), &user(), id, revision())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m.contains("đã chi")));
        let err = service(PaymentWrite::AllocationsRejected(vec![(
            0,
            AllocationRejection::NotPosted {
                invoice_number: "VI2612-0002".into(),
                status: InvoiceStatus::Cancelled,
            },
        )]))
        .submit(grant(), &user(), id, revision())
        .await
        .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m) if m.contains("VI2612-0002 đang ở trạng thái đã huỷ")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn reject_and_cancel_need_a_reason() {
        let svc = service(PaymentWrite::NotFound);
        let id = Uuid::now_v7();
        let req = |r: &str| PaymentReasonRequest { reason: r.into() };
        for err in [
            svc.reject(grant(), &user(), id, req("  "))
                .await
                .unwrap_err(),
            svc.cancel(grant(), &user(), id, req("")).await.unwrap_err(),
        ] {
            assert!(matches!(&err, AppError::Validation(m) if m == PAYMENT_REASON_REQUIRED));
        }
        svc.reject(grant(), &user(), id, req(" sai số tiền "))
            .await
            .unwrap_err();
        assert_eq!(*svc.repo.reasons.lock().unwrap(), ["sai số tiền"]);
    }
}
