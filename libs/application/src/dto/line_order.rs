use serde::Deserialize;
use uuid::Uuid;
use validator::Validate;

#[derive(Debug, Deserialize, Validate)]
#[serde(deny_unknown_fields)]
pub struct ReorderLinesRequest {
    #[validate(length(min = 1, message = "Vui lòng gửi thứ tự các dòng"))]
    pub line_ids: Vec<Uuid>,
}
