use std::str::FromStr;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::{entities::purchase_order::UserRef, errors::DomainError};

pub const SYSTEM_ACTOR: &str = "SYSTEM";
pub const SEEDER_ACTOR: &str = "SEEDER";
pub const SYSTEM_ACTORS: [&str; 2] = [SYSTEM_ACTOR, SEEDER_ACTOR];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AuditAction {
    Insert,
    Update,
    Delete,
}

impl AuditAction {
    pub fn as_str(self) -> &'static str {
        match self {
            AuditAction::Insert => "INSERT",
            AuditAction::Update => "UPDATE",
            AuditAction::Delete => "DELETE",
        }
    }
}

impl FromStr for AuditAction {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "INSERT" => Ok(AuditAction::Insert),
            "UPDATE" => Ok(AuditAction::Update),
            "DELETE" => Ok(AuditAction::Delete),
            other => Err(DomainError::InvalidAuditAction(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLogRecord {
    pub id: Uuid,
    pub table_name: String,
    pub record_id: String,
    pub record_label: Option<String>,
    pub action: AuditAction,
    pub changed_by: Option<UserRef>,
    pub is_system: bool,
    pub changed_at: DateTime<Utc>,
    pub transaction_id: Option<String>,
    pub changed_fields: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditLogDetail {
    pub record: AuditLogRecord,
    pub old_data: Option<Value>,
    pub new_data: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelPart {
    Column(&'static str),
    FirstOf(&'static [&'static str]),
    Prefixed(&'static str, &'static str),
    Month(&'static str),
    Ref {
        column: &'static str,
        table: &'static str,
    },
}

impl LabelPart {
    pub fn columns(self) -> Vec<&'static str> {
        match self {
            LabelPart::Column(column)
            | LabelPart::Prefixed(_, column)
            | LabelPart::Month(column)
            | LabelPart::Ref { column, .. } => vec![column],
            LabelPart::FirstOf(columns) => columns.to_vec(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditTable {
    pub name: &'static str,
    pub label: &'static str,
    pub keys: &'static [&'static str],
    pub parts: &'static [LabelPart],
}

const ID: &[&str] = &["id"];
const FILE_ID: &[&str] = &["file_id"];
const ISSUE_ID: &[&str] = &["issue_id"];

const CODE_NAME: &[LabelPart] = &[LabelPart::Column("code"), LabelPart::Column("name")];

const USER: &[LabelPart] = &[reference("user_id", "users")];

const ITEM: &[LabelPart] = &[reference("item_id", "items")];

const fn reference(column: &'static str, table: &'static str) -> LabelPart {
    LabelPart::Ref { column, table }
}

const fn table(
    name: &'static str,
    label: &'static str,
    keys: &'static [&'static str],
    parts: &'static [LabelPart],
) -> AuditTable {
    AuditTable {
        name,
        label,
        keys,
        parts,
    }
}

macro_rules! number {
    ($column:literal) => {
        &[LabelPart::Column($column)]
    };
}

macro_rules! line_of {
    ($column:literal, $table:literal) => {
        &[
            reference($column, $table),
            LabelPart::Prefixed("dòng ", "line_no"),
        ]
    };
}

pub const AUDIT_TABLES: &[AuditTable] = &[
    table("items", "Hàng hoá", ID, CODE_NAME),
    table(
        "item_uom_conversions",
        "Quy đổi đơn vị của hàng",
        &["item_id", "uom_id"],
        &[reference("item_id", "items"), reference("uom_id", "uoms")],
    ),
    table("item_documents", "Tài liệu hàng hoá", FILE_ID, ITEM),
    table("item_images", "Ảnh hàng hoá", FILE_ID, ITEM),
    table("uoms", "Đơn vị tính", ID, CODE_NAME),
    table("vendors", "Nhà cung cấp", ID, CODE_NAME),
    table(
        "vendor_items",
        "Hàng của nhà cung cấp",
        &["vendor_id", "item_id"],
        &[
            reference("vendor_id", "vendors"),
            reference("item_id", "items"),
        ],
    ),
    table(
        "vendor_lots",
        "Lô nhà cung cấp",
        ID,
        number!("vendor_lot_code"),
    ),
    table(
        "report_signers",
        "Người ký báo cáo",
        &["report", "position"],
        &[LabelPart::Prefixed("vị trí ", "position")],
    ),
    table("customers", "Khách hàng", ID, CODE_NAME),
    table(
        "customer_addresses",
        "Địa chỉ giao của khách",
        ID,
        &[
            reference("customer_id", "customers"),
            LabelPart::Column("label"),
        ],
    ),
    table("locations", "Kho", ID, CODE_NAME),
    table("warehouse_zones", "Khu vực kho", ID, CODE_NAME),
    table("storage_bins", "Vị trí kho", ID, CODE_NAME),
    table("purchase_orders", "Đơn mua hàng", ID, number!("po_number")),
    table(
        "purchase_order_lines",
        "Dòng đơn mua hàng",
        ID,
        line_of!("po_id", "purchase_orders"),
    ),
    table("goods_receipts", "Phiếu nhập kho", ID, number!("gr_number")),
    table(
        "goods_receipt_lines",
        "Dòng phiếu nhập kho",
        ID,
        line_of!("gr_id", "goods_receipts"),
    ),
    table(
        "vendor_invoices",
        "Hoá đơn nhà cung cấp",
        ID,
        number!("invoice_number"),
    ),
    table(
        "vendor_invoice_lines",
        "Dòng hoá đơn nhà cung cấp",
        ID,
        line_of!("invoice_id", "vendor_invoices"),
    ),
    table(
        "vendor_payments",
        "Phiếu chi nhà cung cấp",
        ID,
        number!("payment_number"),
    ),
    table(
        "vendor_payment_allocations",
        "Phân bổ phiếu chi",
        ID,
        &[
            reference("payment_id", "vendor_payments"),
            reference("invoice_id", "vendor_invoices"),
        ],
    ),
    table("sales_orders", "Đơn bán hàng", ID, number!("so_number")),
    table(
        "sales_order_lines",
        "Dòng đơn bán hàng",
        ID,
        line_of!("so_id", "sales_orders"),
    ),
    table(
        "customer_returns",
        "Phiếu khách trả hàng",
        ID,
        number!("return_number"),
    ),
    table(
        "customer_return_lines",
        "Dòng phiếu khách trả hàng",
        ID,
        line_of!("return_id", "customer_returns"),
    ),
    table(
        "customer_invoices",
        "Hoá đơn bán",
        ID,
        number!("invoice_number"),
    ),
    table(
        "customer_invoice_lines",
        "Dòng hoá đơn bán",
        ID,
        line_of!("invoice_id", "customer_invoices"),
    ),
    table(
        "customer_receipts",
        "Phiếu thu khách hàng",
        ID,
        number!("receipt_number"),
    ),
    table(
        "customer_settlements",
        "Cấn trừ công nợ khách hàng",
        ID,
        &[
            reference("receipt_id", "customer_receipts"),
            reference("credit_note_id", "customer_invoices"),
            reference("invoice_id", "customer_invoices"),
        ],
    ),
    table("lots", "Lô hàng", ID, number!("lot_code")),
    table("packages", "Thùng hàng", ID, number!("package_code")),
    table(
        "stock_openings",
        "Phiếu tồn đầu kỳ",
        ID,
        number!("opening_number"),
    ),
    table(
        "stock_opening_lines",
        "Dòng phiếu tồn đầu kỳ",
        ID,
        line_of!("opening_id", "stock_openings"),
    ),
    table(
        "stock_transfers",
        "Phiếu chuyển kho",
        ID,
        number!("transfer_number"),
    ),
    table(
        "stock_transfer_lines",
        "Dòng phiếu chuyển kho",
        ID,
        line_of!("transfer_id", "stock_transfers"),
    ),
    table(
        "stock_issues",
        "Phiếu xuất kho",
        ID,
        number!("issue_number"),
    ),
    table(
        "stock_issue_lines",
        "Dòng phiếu xuất kho",
        ID,
        line_of!("issue_id", "stock_issues"),
    ),
    table(
        "delivery_confirmations",
        "Xác nhận nhận hàng",
        ISSUE_ID,
        &[reference("issue_id", "stock_issues")],
    ),
    table(
        "stock_adjustments",
        "Phiếu điều chỉnh tồn",
        ID,
        number!("adjustment_number"),
    ),
    table(
        "stock_adjustment_lines",
        "Dòng phiếu điều chỉnh tồn",
        ID,
        line_of!("adjustment_id", "stock_adjustments"),
    ),
    table("stock_counts", "Phiếu kiểm kê", ID, number!("count_number")),
    table(
        "stock_count_lines",
        "Dòng phiếu kiểm kê",
        ID,
        line_of!("count_id", "stock_counts"),
    ),
    table(
        "stock_count_packages",
        "Thùng đã quét khi kiểm kê",
        ID,
        &[
            reference("count_id", "stock_counts"),
            reference("package_id", "packages"),
        ],
    ),
    table(
        "stock_reservations",
        "Giữ hàng",
        ID,
        &[
            reference("production_order_id", "production_orders"),
            reference("lot_id", "lots"),
        ],
    ),
    table(
        "inventory_periods",
        "Kỳ kho",
        &["period"],
        &[LabelPart::Month("period")],
    ),
    table(
        "boms",
        "Công thức",
        ID,
        &[
            reference("item_id", "items"),
            LabelPart::Prefixed("phiên bản ", "version"),
        ],
    ),
    table(
        "bom_lines",
        "Dòng công thức",
        ID,
        line_of!("bom_id", "boms"),
    ),
    table(
        "bom_phases",
        "Công đoạn của công thức",
        ID,
        &[
            reference("bom_id", "boms"),
            LabelPart::Prefixed("pha ", "code"),
        ],
    ),
    table(
        "item_specs",
        "Tiêu chuẩn chất lượng",
        ID,
        &[
            reference("item_id", "items"),
            LabelPart::Prefixed("phiên bản ", "version"),
        ],
    ),
    table(
        "item_spec_criteria",
        "Chỉ tiêu của tiêu chuẩn",
        ID,
        line_of!("spec_id", "item_specs"),
    ),
    table(
        "lot_test_reports",
        "Phiếu kiểm nghiệm",
        ID,
        number!("report_number"),
    ),
    table(
        "lot_test_report_results",
        "Kết quả kiểm nghiệm",
        ID,
        line_of!("report_id", "lot_test_reports"),
    ),
    table(
        "bom_steps",
        "Bước sản xuất của công thức",
        ID,
        line_of!("bom_id", "boms"),
    ),
    table(
        "batch_records",
        "Hồ sơ lô sản xuất",
        ID,
        number!("record_number"),
    ),
    table(
        "batch_record_steps",
        "Bước của hồ sơ lô",
        ID,
        line_of!("record_id", "batch_records"),
    ),
    table("deviations", "Phiếu sai lệch", ID, number!("doc_number")),
    table(
        "deviation_lots",
        "Lô của phiếu sai lệch",
        ID,
        &[
            reference("deviation_id", "deviations"),
            reference("lot_id", "lots"),
        ],
    ),
    table("complaints", "Khiếu nại", ID, number!("doc_number")),
    table(
        "controlled_documents",
        "Tài liệu",
        ID,
        number!("doc_number"),
    ),
    table(
        "training_records",
        "Hồ sơ đào tạo",
        ID,
        number!("doc_number"),
    ),
    table(
        "internal_audits",
        "Đợt tự kiểm tra",
        ID,
        number!("doc_number"),
    ),
    table("equipment", "Thiết bị", ID, number!("code")),
    table(
        "equipment_logs",
        "Nhật ký thiết bị",
        ID,
        &[reference("equipment_id", "equipment")],
    ),
    table(
        "production_orders",
        "Lệnh sản xuất",
        ID,
        number!("order_number"),
    ),
    table(
        "production_plans",
        "Kế hoạch sản xuất",
        ID,
        number!("plan_number"),
    ),
    table(
        "production_plan_lines",
        "Dòng kế hoạch sản xuất",
        ID,
        line_of!("plan_id", "production_plans"),
    ),
    table(
        "production_plan_materials",
        "Nhu cầu vật tư của kế hoạch",
        ID,
        &[
            reference("plan_id", "production_plans"),
            reference("item_id", "items"),
        ],
    ),
    table(
        "production_order_materials",
        "Vật tư của lệnh sản xuất",
        ID,
        line_of!("order_id", "production_orders"),
    ),
    table(
        "production_order_phases",
        "Công đoạn của lệnh sản xuất",
        ID,
        &[
            reference("order_id", "production_orders"),
            LabelPart::Prefixed("pha ", "code"),
        ],
    ),
    table(
        "production_receipts",
        "Phiếu nhập thành phẩm",
        ID,
        number!("receipt_number"),
    ),
    table(
        "production_returns",
        "Phiếu trả vật tư",
        ID,
        number!("return_number"),
    ),
    table(
        "production_return_lines",
        "Dòng phiếu trả vật tư",
        ID,
        line_of!("return_id", "production_returns"),
    ),
    table(
        "users",
        "Người dùng",
        ID,
        &[LabelPart::FirstOf(&["username", "email"])],
    ),
    table("user_avatars", "Ảnh đại diện", FILE_ID, USER),
    table(
        "user_roles",
        "Vai trò của người dùng",
        &["user_id", "role_id"],
        &[reference("user_id", "users"), reference("role_id", "roles")],
    ),
    table("password_tokens", "Liên kết đặt mật khẩu", ID, USER),
    table(
        "notification_preferences",
        "Tuỳ chọn thông báo",
        &["user_id", "type"],
        &[reference("user_id", "users"), LabelPart::Column("type")],
    ),
    table("roles", "Vai trò", ID, number!("name")),
    table(
        "role_permissions",
        "Quyền của vai trò",
        &["role_id", "permission_id"],
        &[
            reference("role_id", "roles"),
            reference("permission_id", "permissions"),
        ],
    ),
    table(
        "role_grantable_roles",
        "Vai trò được phép gán",
        &["role_id", "grantable_role_id"],
        &[
            reference("role_id", "roles"),
            reference("grantable_role_id", "roles"),
        ],
    ),
    table("permissions", "Quyền", ID, number!("code")),
    table("files", "Tệp đính kèm", ID, number!("original_name")),
];

pub fn audit_table(name: &str) -> Option<&'static AuditTable> {
    AUDIT_TABLES.iter().find(|t| t.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actions_round_trip_through_db_strings() {
        for action in [
            AuditAction::Insert,
            AuditAction::Update,
            AuditAction::Delete,
        ] {
            assert_eq!(AuditAction::from_str(action.as_str()).unwrap(), action);
            assert_eq!(serde_json::to_value(action).unwrap(), action.as_str());
        }
        assert!(AuditAction::from_str("insert").is_err());
    }

    #[test]
    fn tables_are_unique_and_references_point_to_known_tables() {
        for (i, t) in AUDIT_TABLES.iter().enumerate() {
            assert!(
                !AUDIT_TABLES[..i].iter().any(|o| o.name == t.name),
                "{} bị lặp",
                t.name
            );
            assert!(!t.label.trim().is_empty() && !t.parts.is_empty());
            for part in t.parts {
                if let LabelPart::Ref { table, .. } = part {
                    let target = audit_table(table).expect("bảng được trỏ tới");
                    assert_eq!(target.keys, ID, "{table}");
                }
            }
        }
    }

    #[test]
    fn phase_three_tables_have_labels() {
        for name in [
            "customers",
            "customer_addresses",
            "sales_orders",
            "sales_order_lines",
            "customer_returns",
            "customer_return_lines",
            "customer_invoices",
            "customer_invoice_lines",
            "customer_receipts",
            "customer_settlements",
            "vendor_payments",
            "vendor_payment_allocations",
            "report_signers",
            "delivery_confirmations",
            "production_plans",
            "production_plan_lines",
            "production_plan_materials",
        ] {
            assert!(audit_table(name).is_some(), "{name}");
        }
    }
}
