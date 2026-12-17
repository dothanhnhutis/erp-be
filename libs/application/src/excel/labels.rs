use domain::entities::{
    item::ItemType,
    purchase_order::PoStatus,
    sales_order::SoStatus,
    stock::{LotStatus, MovementType, StockDocKind},
    warehouse::BinType,
};

use crate::dto::purchasing::UserRefResponse;

pub fn item_type(t: ItemType) -> &'static str {
    match t {
        ItemType::RawMaterial => "Nguyên liệu",
        ItemType::Packaging => "Bao bì",
        ItemType::FinishedGood => "Thành phẩm",
        ItemType::SemiFinished => "Bán thành phẩm",
        ItemType::Solvent => "Dung môi",
    }
}

pub fn lot_status(s: LotStatus) -> &'static str {
    match s {
        LotStatus::Quarantine => "Chờ QC",
        LotStatus::Released => "Đã duyệt",
        LotStatus::Rejected => "Không đạt",
        LotStatus::Retest => "Chờ kiểm nghiệm lại",
    }
}

pub fn bin_type(t: BinType) -> &'static str {
    match t {
        BinType::Temporary => "Tạm trữ",
        BinType::Preservation => "Bảo quản",
        BinType::Disposal => "Loại bỏ",
        BinType::Returns => "Hàng trả về",
    }
}

pub fn movement_type(t: MovementType) -> &'static str {
    match t {
        MovementType::Opening => "Tồn đầu kỳ",
        MovementType::Receipt => "Nhập kho",
        MovementType::TransferOut => "Chuyển đi",
        MovementType::TransferIn => "Chuyển đến",
        MovementType::Issue => "Xuất kho",
        MovementType::ReturnOut => "Trả NCC",
        MovementType::Scrap => "Huỷ hàng",
        MovementType::Adjustment => "Điều chỉnh",
        MovementType::ProductionIn => "Nhập sản xuất",
        MovementType::ProductionReturn => "Trả vật tư",
        MovementType::CustomerReturn => "Khách trả hàng",
        MovementType::CostAdjustment => "Điều chỉnh giá vốn",
    }
}

pub fn stock_doc_kind(k: StockDocKind) -> &'static str {
    match k {
        StockDocKind::Opening => "Tồn đầu kỳ",
        StockDocKind::GoodsReceipt => "Nhập kho",
        StockDocKind::Transfer => "Chuyển kho",
        StockDocKind::Issue => "Xuất kho",
        StockDocKind::Count => "Kiểm kê",
        StockDocKind::Adjustment => "Điều chỉnh tồn",
        StockDocKind::ProductionReceipt => "Nhập thành phẩm",
        StockDocKind::ProductionReturn => "Trả vật tư",
        StockDocKind::CustomerReturn => "Khách trả hàng",
        StockDocKind::VendorInvoice => "Hoá đơn NCC",
    }
}

pub fn po_status(s: PoStatus) -> &'static str {
    match s {
        PoStatus::Draft => "Nháp",
        PoStatus::Confirmed => "Đã xác nhận",
        PoStatus::PartiallyReceived => "Nhận một phần",
        PoStatus::Received => "Đã nhận đủ",
        PoStatus::Closed => "Đã đóng",
        PoStatus::Cancelled => "Đã huỷ",
    }
}

pub fn so_status(s: SoStatus) -> &'static str {
    match s {
        SoStatus::Draft => "Nháp",
        SoStatus::Confirmed => "Đã xác nhận",
        SoStatus::PartiallyDelivered => "Giao một phần",
        SoStatus::Delivered => "Đã giao đủ",
        SoStatus::Closed => "Đã đóng",
        SoStatus::Cancelled => "Đã huỷ",
    }
}

pub fn user(u: &UserRefResponse) -> String {
    u.username.clone().unwrap_or_else(|| u.email.clone())
}
