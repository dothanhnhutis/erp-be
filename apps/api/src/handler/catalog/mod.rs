//! Danh mục hàng hoá: đơn vị tính (`/uoms`) và hàng hoá (`/items`, kèm quy đổi, ảnh, tài
//! liệu). Luật theo dữ liệu (đơn vị chuẩn bị khoá, quy đổi cùng nhóm, chặn xoá khi đang dùng)
//! nằm trong các service `services::catalog`.

pub mod item;
pub mod item_file;
pub mod uom;
