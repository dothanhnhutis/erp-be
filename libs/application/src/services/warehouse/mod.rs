//! Quản lý kho 3 cấp: kho → khu vực → vị trí.
//!
//! - Mã: trim + viết hoa, chỉ chữ cái không dấu / số / `.` `_` `-`, tối đa 20 ký tự.
//! - Không chuyển cấp cha. Tạo con / bật lại con: mọi cấp trên phải đang bật.
//! - Xoá thật, chỉ khi chưa có con và chưa bị tham chiếu; đã có lịch sử thì tắt `is_active`.

pub mod bin;
pub mod location;
pub mod zone;

use domain::repositories::warehouse::{ChildWrite, WarehouseDeletion};

use crate::{errors::AppError, services::master_data};

/// Khớp cột `code VARCHAR(20)`.
pub const CODE_MAX_CHARS: usize = 20;
/// Khớp cột `name VARCHAR(150)`.
pub const NAME_MAX_CHARS: usize = 150;

/// Mã kho / khu vực / vị trí: tối đa [`CODE_MAX_CHARS`].
pub(crate) fn normalize_code(code: &str) -> Result<String, AppError> {
    master_data::normalize_code(code, CODE_MAX_CHARS)
}

/// Tên kho / khu vực / vị trí: tối đa [`NAME_MAX_CHARS`].
pub(crate) fn normalize_name(name: &str, required_message: &str) -> Result<String, AppError> {
    master_data::normalize_name(name, NAME_MAX_CHARS, required_message)
}

/// Thông báo cho từng kết quả ghi của một cấp có cha.
pub(crate) struct ChildMessages {
    pub not_found: &'static str,
    pub parent_not_found: &'static str,
    pub parent_inactive: &'static str,
}

pub(crate) fn child_result<T, R: From<T>>(
    write: ChildWrite<T>,
    msg: &ChildMessages,
) -> Result<R, AppError> {
    match write {
        ChildWrite::Done(record) => Ok(record.into()),
        ChildWrite::NotFound => Err(AppError::NotFound(msg.not_found.into())),
        // Cấp cha nằm trong body → lỗi dữ liệu gửi lên.
        ChildWrite::ParentNotFound => Err(AppError::Validation(msg.parent_not_found.into())),
        ChildWrite::ParentInactive => Err(AppError::Conflict(msg.parent_inactive.into())),
    }
}

/// Thông báo cho từng kết quả xoá. `has_children` nhận số bản ghi con.
pub(crate) struct DeletionMessages {
    pub not_found: &'static str,
    pub has_children: fn(u64) -> String,
    pub referenced: &'static str,
}

pub(crate) fn deletion_result(
    deletion: WarehouseDeletion,
    msg: &DeletionMessages,
) -> Result<(), AppError> {
    match deletion {
        WarehouseDeletion::Deleted => Ok(()),
        WarehouseDeletion::NotFound => Err(AppError::NotFound(msg.not_found.into())),
        WarehouseDeletion::HasChildren(n) => Err(AppError::Conflict((msg.has_children)(n))),
        WarehouseDeletion::Referenced => Err(AppError::Conflict(msg.referenced.into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warehouse_limits_apply() {
        assert_eq!(normalize_code(" kho-01 ").unwrap(), "KHO-01");
        assert!(normalize_code(&"x".repeat(21)).is_err());
        assert!(normalize_name(&"ệ".repeat(150), "x").is_ok());
        assert!(normalize_name(&"a".repeat(151), "x").is_err());
    }

    #[test]
    fn results_map_to_http_errors() {
        let msg = ChildMessages {
            not_found: "nf",
            parent_not_found: "pnf",
            parent_inactive: "pi",
        };
        assert_eq!(
            child_result::<u8, u8>(ChildWrite::Done(7), &msg).unwrap(),
            7
        );
        assert!(
            matches!(child_result::<u8, u8>(ChildWrite::NotFound, &msg), Err(AppError::NotFound(m)) if m == "nf")
        );
        assert!(
            matches!(child_result::<u8, u8>(ChildWrite::ParentNotFound, &msg), Err(AppError::Validation(m)) if m == "pnf")
        );
        assert!(
            matches!(child_result::<u8, u8>(ChildWrite::ParentInactive, &msg), Err(AppError::Conflict(m)) if m == "pi")
        );

        let msg = DeletionMessages {
            not_found: "nf",
            has_children: |n| format!("còn {n}"),
            referenced: "ref",
        };
        assert!(deletion_result(WarehouseDeletion::Deleted, &msg).is_ok());
        assert!(matches!(
            deletion_result(WarehouseDeletion::NotFound, &msg),
            Err(AppError::NotFound(_))
        ));
        assert!(
            matches!(deletion_result(WarehouseDeletion::HasChildren(3), &msg), Err(AppError::Conflict(m)) if m == "còn 3")
        );
        assert!(
            matches!(deletion_result(WarehouseDeletion::Referenced, &msg), Err(AppError::Conflict(m)) if m == "ref")
        );
    }
}
