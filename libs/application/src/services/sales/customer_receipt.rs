use chrono::NaiveDate;
use domain::{
    entities::{
        currency::Currency,
        customer_invoice::{CustomerInvoiceKind, CustomerInvoiceStatus},
        vendor_payment::PaymentStatus,
    },
    permissions::{
        CustomerReceiptApprove, CustomerReceiptCreate, CustomerReceiptDelete,
        CustomerReceiptUpdate, CustomerReceiptView,
    },
    repositories::{
        customer_receipt::{
            CustomerReceiptPatch, CustomerReceiptRepo, NewCustomerReceipt,
            ReceiptAllocationRejection, ReceiptWrite,
        },
        vendor_payment::NewAllocation,
    },
};
use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    authz::{Actor, Granted},
    dto::{
        customer_receipt::{
            CreateCustomerReceiptRequest, CustomerReceiptDetailResponse, CustomerReceiptListQuery,
            CustomerReceiptResponse, UpdateCustomerReceiptRequest,
        },
        pagination::Page,
        purchasing::MAX_LINES_PER_REQUEST,
        vendor_payment::{
            AllocationRequest, AllocationsRequest, PaymentReasonRequest, PaymentRevisionRequest,
        },
    },
    errors::{AppError, VND_RATE_MUST_BE_ONE},
    services::{
        master_data::{DecimalLimit, check_decimal, normalize_optional_text},
        purchasing::purchase_order::{
            INVALID_EXCHANGE_RATE, MONEY_LIMIT, RATE_LIMIT, USD_RATE_REQUIRED,
        },
        sales::customer::CUSTOMER_NOT_FOUND,
        stock::{check_date_range, today_vn},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const RECEIPT_NOT_FOUND: &str = "Không tìm thấy phiếu thu";
pub const RECEIPT_STALE: &str =
    "Phiếu thu đã được người khác thay đổi; tải lại để xem bản mới nhất rồi làm lại";
pub const RECEIPT_USER_REQUIRED: &str =
    "Chỉ người dùng đăng nhập mới lập, gửi duyệt, duyệt hoặc huỷ phiếu thu";
pub const RECEIPT_DATE_IN_FUTURE: &str = "Ngày thu không được sau hôm nay";
pub const INVALID_RECEIPT_AMOUNT: &str =
    "Số tiền thu phải lớn hơn 0, tối đa 13 chữ số phần nguyên và 2 chữ số thập phân";
pub const INVALID_ALLOCATION: &str =
    "Số tiền phân bổ phải lớn hơn 0, tối đa 13 chữ số phần nguyên và 2 chữ số thập phân";
pub const TOO_MANY_ALLOCATIONS: &str = "Tối đa 500 hoá đơn mỗi lần phân bổ";
pub const ALLOCATIONS_REQUIRED: &str = "Vui lòng chọn ít nhất một hoá đơn để phân bổ";
pub const RECEIPT_CURRENCY_LOCKED: &str = "Phiếu thu đã phân bổ vào hoá đơn nên không đổi được loại tiền; bỏ hết phân bổ trước rồi đổi lại";
pub const RECEIPT_SELF_APPROVAL: &str =
    "Người duyệt phải khác người lập và người gửi duyệt phiếu thu";
pub const RECEIPT_REASON_REQUIRED: &str = "Vui lòng nhập lý do (tối đa 500 ký tự)";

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
        PaymentStatus::Posted => "đã thu",
        PaymentStatus::Cancelled => "đã huỷ",
    }
}

fn invoice_status_label(status: CustomerInvoiceStatus) -> &'static str {
    match status {
        CustomerInvoiceStatus::Draft => "nháp",
        CustomerInvoiceStatus::Posted => "đã ghi sổ",
        CustomerInvoiceStatus::Cancelled => "đã huỷ",
    }
}

pub(crate) fn invoice_kind_label(kind: CustomerInvoiceKind) -> &'static str {
    match kind {
        CustomerInvoiceKind::Invoice => "Hoá đơn bán",
        CustomerInvoiceKind::CreditNote => "Điều chỉnh giảm",
        CustomerInvoiceKind::Opening => "Số dư đầu kỳ",
    }
}

fn wrong_status(op: Op, status: PaymentStatus) -> AppError {
    let rule = match op {
        Op::Create | Op::Update => "Chỉ sửa được phiếu thu nháp",
        Op::Delete => "Chỉ xoá được phiếu thu nháp",
        Op::Allocate => "Chỉ thay được phân bổ của phiếu thu nháp",
        Op::AddAllocations => "Chỉ phân bổ thêm được phần khách trả trước của phiếu đã thu",
        Op::Submit => "Chỉ gửi duyệt được phiếu thu nháp",
        Op::Approve | Op::Reject => "Chỉ duyệt / trả lại được phiếu thu đang chờ duyệt",
        Op::Cancel => "Chỉ huỷ được phiếu đã thu",
    };
    AppError::Conflict(format!(
        "{rule} (phiếu đang ở trạng thái {})",
        status_label(status)
    ))
}

fn rejection_reason(r: &ReceiptAllocationRejection) -> String {
    match r {
        ReceiptAllocationRejection::InvoiceNotFound => "hoá đơn không tồn tại".into(),
        ReceiptAllocationRejection::Duplicate { invoice_number } => {
            format!("hoá đơn {invoice_number} bị chọn nhiều lần")
        }
        ReceiptAllocationRejection::OtherCustomer { invoice_number } => {
            format!("hoá đơn {invoice_number} của khách hàng khác")
        }
        ReceiptAllocationRejection::NotDebt {
            invoice_number,
            kind,
        } => format!(
            "{invoice_number} là {}, chỉ thu vào hoá đơn bán hoặc số dư nợ đầu kỳ",
            invoice_kind_label(*kind).to_lowercase()
        ),
        ReceiptAllocationRejection::NotPosted {
            invoice_number,
            status,
        } => format!(
            "hoá đơn {invoice_number} đang ở trạng thái {}, chỉ thu vào hoá đơn đã ghi sổ",
            invoice_status_label(*status)
        ),
        ReceiptAllocationRejection::CurrencyMismatch {
            invoice_number,
            currency,
        } => format!(
            "hoá đơn {invoice_number} dùng tiền {}, khác loại tiền của phiếu thu",
            currency.as_str()
        ),
        ReceiptAllocationRejection::OverOutstanding {
            invoice_number,
            outstanding,
        } => format!("vượt số còn nợ của hoá đơn {invoice_number} (còn {outstanding})"),
    }
}

fn rejections(op: Op, rejected: &[(i32, ReceiptAllocationRejection)]) -> AppError {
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

fn map_write<T>(written: ReceiptWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        ReceiptWrite::Done(value) => Ok(value),
        ReceiptWrite::NotFound => Err(AppError::NotFound(RECEIPT_NOT_FOUND.into())),
        ReceiptWrite::WrongStatus(status) => Err(wrong_status(op, status)),
        ReceiptWrite::Stale => Err(AppError::Stale(RECEIPT_STALE.into())),
        ReceiptWrite::CustomerNotFound => Err(AppError::Validation(CUSTOMER_NOT_FOUND.into())),
        ReceiptWrite::ExchangeRateRequired => Err(AppError::Validation(USD_RATE_REQUIRED.into())),
        ReceiptWrite::CurrencyLocked => Err(AppError::Conflict(RECEIPT_CURRENCY_LOCKED.into())),
        ReceiptWrite::AmountBelowAllocated { allocated } => Err(AppError::Validation(format!(
            "Số tiền thu nhỏ hơn số đã phân bổ vào hoá đơn ({allocated}); bớt phân bổ trước"
        ))),
        ReceiptWrite::AllocationsExceedAmount {
            requested,
            available,
        } => Err(AppError::Validation(format!(
            "Tổng phân bổ ({requested}) vượt số tiền còn phân bổ được của phiếu thu ({available})"
        ))),
        ReceiptWrite::AllocationsRejected(rejected) => Err(rejections(op, &rejected)),
        ReceiptWrite::SelfApproval => Err(AppError::Forbidden(RECEIPT_SELF_APPROVAL.into())),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(RECEIPT_USER_REQUIRED.into()))
}

fn rate(value: Option<Decimal>) -> Result<Option<Decimal>, AppError> {
    value
        .map(|r| check_decimal(r, RATE_LIMIT, INVALID_EXCHANGE_RATE))
        .transpose()
}

fn check_receipt_date(date: NaiveDate) -> Result<NaiveDate, AppError> {
    if date > today_vn() {
        return Err(AppError::Validation(RECEIPT_DATE_IN_FUTURE.into()));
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
        .ok_or_else(|| AppError::Validation(RECEIPT_REASON_REQUIRED.into()))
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

pub struct CustomerReceiptService<R: CustomerReceiptRepo> {
    repo: R,
}

impl<R: CustomerReceiptRepo> CustomerReceiptService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<CustomerReceiptView>,
        query: CustomerReceiptListQuery,
    ) -> Result<Page<CustomerReceiptResponse>, AppError> {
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
        _granted: Granted<CustomerReceiptView>,
        id: Uuid,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(RECEIPT_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<CustomerReceiptCreate>,
        actor: &Actor,
        req: CreateCustomerReceiptRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        let currency = req.currency.unwrap_or(Currency::Vnd);
        let exchange_rate = rate(req.exchange_rate)?;
        check_rate(Some(currency), exchange_rate)?;
        let receipt = NewCustomerReceipt {
            customer_id: req.customer_id,
            receipt_date: check_receipt_date(req.receipt_date)?,
            method: req.method,
            reference_no: req
                .reference_no
                .as_deref()
                .and_then(normalize_optional_text),
            currency,
            exchange_rate: exchange_rate.unwrap_or(Decimal::ONE),
            amount: check_decimal(req.amount, AMOUNT_LIMIT, INVALID_RECEIPT_AMOUNT)?,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
            allocations: allocations(req.allocations)?,
        };
        let detail = map_write(
            self.repo.create(receipt, &actor.audit_id()).await?,
            Op::Create,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), receipt_id = %detail.receipt.id,
            receipt_number = %detail.receipt.receipt_number,
            allocations = detail.allocations.len(),
            "đã lập phiếu thu"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<CustomerReceiptUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateCustomerReceiptRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        let exchange_rate = rate(req.exchange_rate)?;
        check_rate(req.currency, exchange_rate)?;
        let patch = CustomerReceiptPatch {
            receipt_date: req.receipt_date.map(check_receipt_date).transpose()?,
            method: req.method,
            reference_no: req.reference_no.as_deref().map(normalize_optional_text),
            currency: req.currency,
            exchange_rate,
            amount: req
                .amount
                .map(|a| check_decimal(a, AMOUNT_LIMIT, INVALID_RECEIPT_AMOUNT))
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
        tracing::info!(actor = %actor.audit_id(), receipt_id = %id, "đã sửa phiếu thu");
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<CustomerReceiptDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), receipt_id = %id, "đã xoá phiếu thu nháp");
        Ok(())
    }

    pub async fn replace_allocations(
        &self,
        _granted: Granted<CustomerReceiptUpdate>,
        actor: &Actor,
        id: Uuid,
        req: AllocationsRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        let lines = allocations(req.allocations)?;
        let detail = map_write(
            self.repo
                .replace_allocations(id, req.revision, lines, &actor.audit_id())
                .await?,
            Op::Allocate,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), receipt_id = %id,
            allocations = detail.allocations.len(),
            "đã thay phân bổ phiếu thu"
        );
        Ok(detail.into())
    }

    pub async fn add_allocations(
        &self,
        _granted: Granted<CustomerReceiptUpdate>,
        actor: &Actor,
        id: Uuid,
        req: AllocationsRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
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
            actor = %actor.audit_id(), receipt_id = %id, added,
            "đã phân bổ thêm khoản khách trả trước"
        );
        Ok(detail.into())
    }

    pub async fn submit(
        &self,
        _granted: Granted<CustomerReceiptUpdate>,
        actor: &Actor,
        id: Uuid,
        req: PaymentRevisionRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .submit(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Submit,
        )?;
        tracing::info!(actor = %actor.audit_id(), receipt_id = %id, "đã gửi duyệt phiếu thu");
        Ok(detail.into())
    }

    pub async fn approve(
        &self,
        _granted: Granted<CustomerReceiptApprove>,
        actor: &Actor,
        id: Uuid,
        req: PaymentRevisionRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .approve(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Approve,
        )?;
        tracing::info!(actor = %actor.audit_id(), receipt_id = %id, "đã duyệt phiếu thu");
        Ok(detail.into())
    }

    pub async fn reject(
        &self,
        _granted: Granted<CustomerReceiptApprove>,
        actor: &Actor,
        id: Uuid,
        req: PaymentReasonRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .reject(id, user, reason, &actor.audit_id())
                .await?,
            Op::Reject,
        )?;
        tracing::info!(actor = %actor.audit_id(), receipt_id = %id, "đã trả lại phiếu thu");
        Ok(detail.into())
    }

    pub async fn cancel(
        &self,
        _granted: Granted<CustomerReceiptApprove>,
        actor: &Actor,
        id: Uuid,
        req: PaymentReasonRequest,
    ) -> Result<CustomerReceiptDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = reason(&req.reason)?;
        let detail = map_write(
            self.repo
                .cancel(id, user, reason, &actor.audit_id())
                .await?,
            Op::Cancel,
        )?;
        tracing::info!(actor = %actor.audit_id(), receipt_id = %id, "đã huỷ phiếu thu");
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{
            customer_receipt::{CustomerReceiptDetail, CustomerReceiptRecord},
            vendor_payment::PaymentMethod,
        },
        pagination::{PageRequest, Paged},
        repositories::{RepoError, customer_receipt::CustomerReceiptFilter},
    };
    use serde_json::{Value, json};

    use super::*;

    #[derive(Default)]
    struct FakeReceipts {
        outcome: Option<ReceiptWrite<()>>,
        created: Mutex<Vec<NewCustomerReceipt>>,
        patches: Mutex<Vec<(i32, CustomerReceiptPatch)>>,
        allocated: Mutex<Vec<(i32, Vec<NewAllocation>)>>,
        reasons: Mutex<Vec<String>>,
    }

    impl FakeReceipts {
        fn answer<T>(&self) -> ReceiptWrite<T> {
            match self.outcome.clone().unwrap_or(ReceiptWrite::NotFound) {
                ReceiptWrite::Done(()) => panic!("fake không dựng chi tiết phiếu thu"),
                ReceiptWrite::NotFound => ReceiptWrite::NotFound,
                ReceiptWrite::WrongStatus(s) => ReceiptWrite::WrongStatus(s),
                ReceiptWrite::Stale => ReceiptWrite::Stale,
                ReceiptWrite::CustomerNotFound => ReceiptWrite::CustomerNotFound,
                ReceiptWrite::ExchangeRateRequired => ReceiptWrite::ExchangeRateRequired,
                ReceiptWrite::CurrencyLocked => ReceiptWrite::CurrencyLocked,
                ReceiptWrite::AmountBelowAllocated { allocated } => {
                    ReceiptWrite::AmountBelowAllocated { allocated }
                }
                ReceiptWrite::AllocationsExceedAmount {
                    requested,
                    available,
                } => ReceiptWrite::AllocationsExceedAmount {
                    requested,
                    available,
                },
                ReceiptWrite::AllocationsRejected(r) => ReceiptWrite::AllocationsRejected(r),
                ReceiptWrite::SelfApproval => ReceiptWrite::SelfApproval,
            }
        }
    }

    type Written = Result<ReceiptWrite<CustomerReceiptDetail>, RepoError>;

    impl CustomerReceiptRepo for FakeReceipts {
        async fn list(
            &self,
            _: &CustomerReceiptFilter,
            _: PageRequest,
        ) -> Result<Paged<CustomerReceiptRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<CustomerReceiptDetail>, RepoError> {
            Ok(None)
        }
        async fn create(&self, receipt: NewCustomerReceipt, _: &str) -> Written {
            self.created.lock().unwrap().push(receipt);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            revision: i32,
            patch: CustomerReceiptPatch,
            _: &str,
        ) -> Written {
            self.patches.lock().unwrap().push((revision, patch));
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<ReceiptWrite<()>, RepoError> {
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

    fn service(outcome: ReceiptWrite<()>) -> CustomerReceiptService<FakeReceipts> {
        CustomerReceiptService::new(FakeReceipts {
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

    fn create_req(extra: Value) -> CreateCustomerReceiptRequest {
        let mut base = json!({
            "customer_id": Uuid::now_v7(), "receipt_date": today_vn(),
            "method": "CASH", "amount": "1000000"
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
        let svc = service(ReceiptWrite::CustomerNotFound);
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
        assert!(matches!(&err, AppError::Validation(m) if m == CUSTOMER_NOT_FOUND));
        let created = svc.repo.created.lock().unwrap();
        let r = &created[0];
        assert_eq!(r.currency, Currency::Vnd);
        assert_eq!(r.exchange_rate, Decimal::ONE);
        assert_eq!(r.method, PaymentMethod::Cash);
        assert_eq!(r.reference_no.as_deref(), Some("UNC-01"));
        assert_eq!(r.notes, None);
        assert_eq!(Some(r.created_by), actor.user_id());
        assert_eq!(r.allocations[0].invoice_id, invoice);
        assert_eq!(r.allocations[0].amount.to_string(), "250000.5");
    }

    #[tokio::test]
    async fn create_rejects_bad_input() {
        let svc = service(ReceiptWrite::NotFound);
        let actor = user();
        let tomorrow = today_vn().succ_opt().unwrap();
        for (body, message) in [
            (json!({"amount": "0"}), INVALID_RECEIPT_AMOUNT),
            (json!({"amount": "1.005"}), INVALID_RECEIPT_AMOUNT),
            (json!({"receipt_date": tomorrow}), RECEIPT_DATE_IN_FUTURE),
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
        assert!(matches!(&err, AppError::Forbidden(m) if m == RECEIPT_USER_REQUIRED));
        assert!(svc.repo.created.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn update_needs_a_change_and_passes_revision() {
        let svc = service(ReceiptWrite::Stale);
        let id = Uuid::now_v7();
        let req = |v: Value| serde_json::from_value::<UpdateCustomerReceiptRequest>(v).unwrap();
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
        assert!(matches!(&err, AppError::Stale(m) if m == RECEIPT_STALE));
        let patches = svc.repo.patches.lock().unwrap();
        assert_eq!(patches[0].0, 4);
        assert_eq!(patches[0].1.reference_no, Some(None));
        assert!(
            serde_json::from_value::<UpdateCustomerReceiptRequest>(json!({"amount": "5"})).is_err()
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
        let over = ReceiptWrite::AllocationsRejected(vec![(
            1,
            ReceiptAllocationRejection::OverOutstanding {
                invoice_number: "SI2612-0001".into(),
                outstanding: Decimal::from(7),
            },
        )]);
        let svc = service(over);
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
                if m == "Dòng 1: vượt số còn nợ của hoá đơn SI2612-0001 (còn 7)"),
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
        let err = service(ReceiptWrite::SelfApproval)
            .approve(grant(), &user(), id, revision())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Forbidden(m) if m == RECEIPT_SELF_APPROVAL));
        let err = service(ReceiptWrite::WrongStatus(PaymentStatus::Posted))
            .submit(grant(), &user(), id, revision())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m.contains("đã thu")));
        let err = service(ReceiptWrite::AllocationsRejected(vec![
            (
                0,
                ReceiptAllocationRejection::NotPosted {
                    invoice_number: "SI2612-0002".into(),
                    status: CustomerInvoiceStatus::Cancelled,
                },
            ),
            (
                0,
                ReceiptAllocationRejection::NotDebt {
                    invoice_number: "CN2612-0001".into(),
                    kind: CustomerInvoiceKind::CreditNote,
                },
            ),
        ]))
        .submit(grant(), &user(), id, revision())
        .await
        .unwrap_err();
        assert!(
            matches!(&err, AppError::Conflict(m)
                if m.contains("SI2612-0002 đang ở trạng thái đã huỷ")
                    && m.contains("CN2612-0001 là điều chỉnh giảm")),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn reject_and_cancel_need_a_reason() {
        let svc = service(ReceiptWrite::NotFound);
        let id = Uuid::now_v7();
        let req = |r: &str| PaymentReasonRequest { reason: r.into() };
        for err in [
            svc.reject(grant(), &user(), id, req("  "))
                .await
                .unwrap_err(),
            svc.cancel(grant(), &user(), id, req("")).await.unwrap_err(),
        ] {
            assert!(matches!(&err, AppError::Validation(m) if m == RECEIPT_REASON_REQUIRED));
        }
        svc.cancel(grant(), &user(), id, req(" thu nhầm "))
            .await
            .unwrap_err();
        assert_eq!(*svc.repo.reasons.lock().unwrap(), ["thu nhầm"]);
    }
}
