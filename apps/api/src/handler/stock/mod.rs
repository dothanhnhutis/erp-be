//! Kho: tồn / sổ kho / thẻ kho / nhập – xuất – tồn (`/stock`), lô nội bộ (`/lots`), lô NCC +
//! COA (`/vendor-lots`), phiếu tồn đầu kỳ (`/stock-openings`), phiếu nhập (`/goods-receipts`),
//! chuyển kho, xuất kho, điều chỉnh, kiểm kê, thùng + nhãn, khoá sổ theo tháng
//! (`/inventory-periods`), cảnh báo kho (`/stock/alerts`).
//! Luật nằm trong `services::stock`.

pub mod adjustment;
pub mod alert;
pub mod count;
pub mod issue;
pub mod lot;
pub mod opening;
pub mod package;
pub mod period;
pub mod query;
pub mod receipt;
pub mod transfer;
pub mod vendor_lot;
