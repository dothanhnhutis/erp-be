pub mod labels;
mod sheet;

pub use sheet::{Cell, Column, Sheet, Text};

use chrono::NaiveDate;
use domain::{
    pagination::{PageRequest, Paged},
    repositories::RepoError,
};
use tokio::sync::{Semaphore, SemaphorePermit};

use crate::{errors::AppError, services::stock::today_vn};

pub const XLSX_MIME: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
pub const MAX_EXPORT_ROWS: u32 = 50_000;

const MAX_CONCURRENT_EXPORTS: usize = 2;
const BUILD_FAILED: &str = "không tạo được file Excel";

static SLOTS: Semaphore = Semaphore::const_new(MAX_CONCURRENT_EXPORTS);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportFile {
    pub file_name: String,
    pub bytes: Vec<u8>,
}

pub struct Export {
    report: &'static str,
    slot: SemaphorePermit<'static>,
}

impl Export {
    pub async fn begin(report: &'static str) -> Result<Self, AppError> {
        let slot = SLOTS
            .acquire()
            .await
            .map_err(|e| AppError::Internal(format!("{BUILD_FAILED}: {e}")))?;
        Ok(Self { report, slot })
    }

    pub async fn rows<R, T, F, Fut>(&self, fetch: F) -> Result<Vec<T>, AppError>
    where
        T: From<R>,
        F: Fn(PageRequest) -> Fut,
        Fut: Future<Output = Result<Paged<R>, RepoError>>,
    {
        check_row_limit(fetch(COUNT_ONLY).await?.total)?;
        let found = fetch(ALL_ROWS).await?;
        check_row_limit(found.total)?;
        Ok(found.items.into_iter().map(T::from).collect())
    }

    pub async fn finish(self, sheets: Vec<Sheet>) -> Result<ExportFile, AppError> {
        let Self { report, slot } = self;
        let bytes = tokio::task::spawn_blocking(move || {
            let bytes = sheet::render(sheets);
            drop(slot);
            bytes
        })
        .await
        .map_err(|e| AppError::Internal(format!("{BUILD_FAILED}: {e}")))?
        .map_err(|e| AppError::Internal(format!("{BUILD_FAILED}: {e}")))?;
        Ok(ExportFile {
            file_name: file_name(report, today_vn()),
            bytes,
        })
    }
}

pub const COUNT_ONLY: PageRequest = PageRequest {
    page: 1,
    page_size: 0,
};

pub const ALL_ROWS: PageRequest = PageRequest {
    page: 1,
    page_size: MAX_EXPORT_ROWS,
};

pub async fn export_list<R, T, F, Fut>(
    report: &'static str,
    sheet: &'static str,
    columns: Vec<Column<T>>,
    fetch: F,
) -> Result<ExportFile, AppError>
where
    T: From<R> + Send + 'static,
    F: Fn(PageRequest) -> Fut,
    Fut: Future<Output = Result<Paged<R>, RepoError>>,
{
    let export = Export::begin(report).await?;
    let rows = export.rows(fetch).await?;
    export.finish(vec![Sheet::new(sheet, columns, rows)]).await
}

pub fn check_row_limit(total: u64) -> Result<(), AppError> {
    if total <= u64::from(MAX_EXPORT_ROWS) {
        return Ok(());
    }
    Err(AppError::Validation(format!(
        "Kết quả có {} dòng, vượt giới hạn {} dòng mỗi lần xuất Excel; hãy thu hẹp bộ lọc",
        grouped(total),
        grouped(u64::from(MAX_EXPORT_ROWS))
    )))
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

fn file_name(report: &str, day: NaiveDate) -> String {
    format!("{report}_{}.xlsx", day.format("%Y%m%d"))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    struct Row(u32);

    impl From<u32> for Row {
        fn from(n: u32) -> Self {
            Row(n * 10)
        }
    }

    #[test]
    fn over_the_limit_is_422_with_a_clear_message() {
        assert!(check_row_limit(50_000).is_ok());
        let Err(AppError::Validation(m)) = check_row_limit(1_250_001) else {
            panic!("cần 422");
        };
        assert!(
            m.contains("1.250.001") && m.contains("50.000") && m.contains("thu hẹp bộ lọc"),
            "{m}"
        );
    }

    #[test]
    fn file_is_named_after_report_and_day() {
        assert_eq!(
            file_name("ton-kho", NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()),
            "ton-kho_20261207.xlsx"
        );
    }

    #[tokio::test]
    async fn rows_are_counted_before_they_are_loaded() {
        let asked = Mutex::new(Vec::new());
        let export = Export::begin("thu").await.unwrap();
        let rejected = export
            .rows::<u32, Row, _, _>(|page| {
                asked.lock().unwrap().push(page.page_size);
                async {
                    Ok(Paged {
                        items: Vec::new(),
                        total: 50_001,
                    })
                }
            })
            .await;
        assert!(matches!(rejected, Err(AppError::Validation(_))));
        assert_eq!(*asked.lock().unwrap(), [0]);

        let rows: Vec<Row> = export
            .rows(|page| async move {
                Ok(Paged {
                    items: (1..=3).take(page.page_size as usize).collect::<Vec<u32>>(),
                    total: 3,
                })
            })
            .await
            .unwrap();
        assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), [10, 20, 30]);
    }
}
