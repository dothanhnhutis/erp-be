use application::{
    excel::{ExportFile, XLSX_MIME},
    media::content_disposition,
};
use axum::{
    http::header,
    response::{IntoResponse, Response},
};

pub struct Excel(pub ExportFile);

impl IntoResponse for Excel {
    fn into_response(self) -> Response {
        let Self(file) = self;
        (
            [
                (header::CONTENT_TYPE, XLSX_MIME.to_owned()),
                (
                    header::CONTENT_DISPOSITION,
                    content_disposition(false, &file.file_name),
                ),
                (header::CACHE_CONTROL, "no-store".to_owned()),
            ],
            file.bytes,
        )
            .into_response()
    }
}
