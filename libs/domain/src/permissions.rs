//! Danh mục permission và role hệ thống — nguồn sự thật duy nhất.
//!
//! - Kiểm tra quyền dùng marker type (vd [`UserCreate`]) qua `Require<P>` / `Actor::require::<P>()`.
//! - Chỗ cần chuỗi (seeder, SQL) dùng hằng trong [`codes`] — không gõ chuỗi tay.
//! - `erp-seeder system` đồng bộ [`ALL`] và [`SYSTEM_ROLES`] xuống DB (idempotent).
//! - Thêm permission mới: thêm MỘT dòng vào `define_permissions!` bên dưới, rồi chạy `erp-seeder system`.

/// Một permission ở dạng kiểu: mỗi permission là một marker type, mã nằm ở associated const.
/// Cho phép kiểm tra quyền theo kiểu (`Require<UserCreate>`) thay vì chuỗi.
pub trait Permission {
    const CODE: &'static str;
}

#[derive(Debug, Clone, Copy)]
pub struct PermissionDef {
    pub code: &'static str,
    pub description: &'static str,
}

/// Sinh cùng lúc từ một danh sách: hằng `codes::*`, marker type và [`ALL`].
/// Mã permission = đúng tên hằng (`stringify!`) → ba thứ không thể lệch nhau.
macro_rules! define_permissions {
    ($( $ty:ident => $code:ident : $desc:literal; )*) => {
        /// Mã permission. Quy ước: `<ĐỐI_TƯỢNG>_<HÀNH_ĐỘNG>`, chữ hoa, gạch dưới.
        pub mod codes {
            $( pub const $code: &str = stringify!($code); )*
        }

        $(
            #[doc = concat!("Permission `", stringify!($code), "`: ", $desc)]
            #[derive(Debug)]
            pub struct $ty;

            impl Permission for $ty {
                const CODE: &'static str = codes::$code;
            }
        )*

        pub const ALL: &[PermissionDef] = &[
            $( PermissionDef { code: codes::$code, description: $desc }, )*
        ];
    };
}

define_permissions! {
    UserView          => USER_VIEW           : "Xem danh sách và chi tiết người dùng";
    UserCreate        => USER_CREATE         : "Tạo người dùng";
    UserUpdate        => USER_UPDATE         : "Cập nhật thông tin và vai trò người dùng";
    UserDeactivate    => USER_DEACTIVATE     : "Vô hiệu hoá / kích hoạt người dùng";
    UserSessionRevoke => USER_SESSION_REVOKE : "Xem và thu hồi phiên đăng nhập của người dùng khác";
    UserDelete        => USER_DELETE         : "Xoá người dùng";

    RoleView          => ROLE_VIEW           : "Xem vai trò";
    RoleCreate        => ROLE_CREATE         : "Tạo vai trò";
    RoleUpdate        => ROLE_UPDATE         : "Cập nhật vai trò và quyền của vai trò";
    RoleDelete        => ROLE_DELETE         : "Xoá vai trò";
}

/// Role hệ thống: định danh bằng `roles.code` (NOT NULL), id do DB sinh.
/// Luật: không xoá / vô hiệu hoá / đổi code; được đổi `name`, `description`
/// (DB chặn bằng trigger `trg_roles_protect_system`).
#[derive(Debug, Clone, Copy)]
pub struct SystemRoleDef {
    pub code: &'static str,
    /// Tên mặc định khi tạo lần đầu; sau đó admin đổi tên thì seeder không ghi đè.
    pub default_name: &'static str,
    pub description: &'static str,
    /// `true` → luôn được gán toàn bộ permission mỗi lần `system` chạy.
    pub grant_all_permissions: bool,
}

pub const SUPER_ADMIN: SystemRoleDef = SystemRoleDef {
    code: "SUPER_ADMIN",
    default_name: "Super Admin",
    description: "Quản trị toàn hệ thống, luôn có mọi quyền",
    grant_all_permissions: true,
};

pub const SYSTEM_ROLES: &[SystemRoleDef] = &[SUPER_ADMIN];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn permission_codes_are_unique_and_well_formed() {
        let mut seen = HashSet::new();
        for p in ALL {
            assert!(seen.insert(p.code), "trùng permission code: {}", p.code);
            assert!(
                p.code.len() <= 100 && p.code.chars().all(|c| c.is_ascii_uppercase() || c == '_'),
                "permission code sai quy ước: {}",
                p.code
            );
        }
    }

    #[test]
    fn marker_types_match_codes() {
        assert_eq!(UserCreate::CODE, codes::USER_CREATE);
        assert_eq!(UserCreate::CODE, "USER_CREATE");
        assert_eq!(RoleDelete::CODE, "ROLE_DELETE");
    }

    #[test]
    fn system_role_codes_are_unique_and_fit_column() {
        let mut seen = HashSet::new();
        for r in SYSTEM_ROLES {
            assert!(seen.insert(r.code), "trùng role code: {}", r.code);
            assert!(r.code.len() <= 50, "role code quá dài: {}", r.code);
        }
    }
}
