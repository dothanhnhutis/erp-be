//! Thùng + in nhãn.
//!
//! - Thùng sinh ra lúc ghi sổ phiếu nhập / tồn đầu kỳ (trong transaction của chứng từ, ở repo
//!   kho); ở đây đọc, quét mã, chia lại trước lần in đầu, và in nhãn.
//! - In nhãn: một transaction — khoá theo từng nhãn (hai người in cùng lúc vẫn chỉ một lần là
//!   "in lần đầu"), ghi `label_prints`, trả dữ liệu nhãn.

use rust_decimal::Decimal;
use uuid::Uuid;

use crate::{
    entities::package::{LabelKind, PackageRecord, PackageScan, PrintedLabel, ScanTarget},
    repositories::RepoError,
};

/// Cách chia lại thùng của lô.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackagePlan {
    /// Chia đều lượng đã nhận của lô thành `n` thùng (thùng cuối nhận phần lẻ).
    Count(u32),
    /// Lượng từng thùng (đơn vị chính); tổng phải bằng lượng đã nhận của lô.
    Quantities(Vec<Decimal>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageWrite<T> {
    Done(T),
    NotFound,
    /// Đã in nhãn của thùng (còn hiệu lực) → không chia lại được.
    AlreadyPrinted,
    /// Lô không còn lượng nhận (chứng từ tạo ra lô đã huỷ).
    NotReceived,
    /// Tổng lượng các thùng khác lượng đã nhận của lô.
    TotalMismatch {
        expected: Decimal,
    },
    /// Lượng quá nhỏ để chia thành ngần ấy thùng.
    CannotSplit,
}

/// Vì sao không in được (cả yêu cầu bị từ chối, không ghi nhật ký nào).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LabelWrite<T> {
    Done(T),
    /// Id không tồn tại.
    NotFound(Vec<Uuid>),
    /// Thùng đã huỷ (mã thùng).
    PackagesVoid(Vec<String>),
    /// Có nhãn đã in trước đó mà yêu cầu không ghi lý do (tên nhãn: mã thùng / mã lô + trạng
    /// thái / đường dẫn vị trí).
    ReasonRequired(Vec<String>),
}

pub trait PackageRepo: Send + Sync {
    /// Mọi thùng của lô (kể cả đã huỷ) theo `seq_no`. `None` nếu lô không tồn tại.
    fn list_for_lot(
        &self,
        lot_id: Uuid,
    ) -> impl Future<Output = Result<Option<Vec<PackageRecord>>, RepoError>> + Send;

    /// Theo mã thùng (đã chuẩn hoá viết hoa).
    fn scan(
        &self,
        package_code: &str,
    ) -> impl Future<Output = Result<Option<PackageScan>, RepoError>> + Send;

    /// Nhận diện mã quét (đã chuẩn hoá viết hoa): thùng → lô → vị trí → hàng; `None` = không khớp.
    fn resolve(
        &self,
        code: &str,
    ) -> impl Future<Output = Result<Option<ScanTarget>, RepoError>> + Send;

    /// Thay toàn bộ thùng còn hiệu lực của lô (chưa in lần nào) bằng bộ mới; `seq_no` tiếp sau
    /// thùng đã huỷ. Lượng đã nhận của lô = tổng bút toán nhập (tồn đầu / phiếu nhập) chưa đảo.
    fn replace(
        &self,
        lot_id: Uuid,
        plan: PackagePlan,
        user_id: Uuid,
        actor: &str,
    ) -> impl Future<Output = Result<PackageWrite<Vec<PackageRecord>>, RepoError>> + Send;

    /// Ghi nhật ký in cho từng id (theo thứ tự gửi lên) và trả dữ liệu nhãn. `reason` bắt buộc
    /// khi có nhãn in lại; được ghi cho mọi dòng của yêu cầu.
    fn print(
        &self,
        kind: LabelKind,
        ids: &[Uuid],
        copies: i32,
        reason: Option<String>,
        user_id: Uuid,
    ) -> impl Future<Output = Result<LabelWrite<Vec<PrintedLabel>>, RepoError>> + Send;
}
