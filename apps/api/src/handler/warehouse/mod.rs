//! Kho 3 cấp: kho → khu vực → vị trí. Luật theo dữ liệu (mã, cấp cha đang tắt, chặn xoá khi
//! còn con) nằm trong các service `services::warehouse`.

pub mod bin;
pub mod location;
pub mod zone;
