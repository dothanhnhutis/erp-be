use application::{
    excel::{ExportFile, XLSX_MIME},
    media::content_disposition,
    word::DOCX_MIME,
};
use axum::{
    http::header,
    response::{IntoResponse, Response},
};

pub struct Excel(pub ExportFile);

pub struct Word(pub ExportFile);

fn attachment(mime: &'static str, file: ExportFile) -> Response {
    (
        [
            (header::CONTENT_TYPE, mime.to_owned()),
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

impl IntoResponse for Excel {
    fn into_response(self) -> Response {
        attachment(XLSX_MIME, self.0)
    }
}

impl IntoResponse for Word {
    fn into_response(self) -> Response {
        attachment(DOCX_MIME, self.0)
    }
}
