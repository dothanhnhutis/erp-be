//! Kho: tồn / sổ kho / thẻ kho / nhập – xuất – tồn (`/stock`), lô nội bộ (`/lots`), lô NCC +
//! COA (`/vendor-lots`), phiếu tồn đầu kỳ (`/stock-openings`), phiếu nhập (`/goods-receipts`).
//! Luật nằm trong `services::stock`.

pub mod lot;
pub mod opening;
pub mod query;
pub mod receipt;
pub mod vendor_lot;
