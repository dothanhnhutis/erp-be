use domain::{
    entities::production::{BomProblem, BomRecord, BomStatus},
    permissions::{BomApprove, BomCreate, BomDelete, BomUpdate, BomView},
    repositories::bom::{BomContent, BomPatch, BomRepo, BomWrite, NewBom, NewBomLine, NewBomPhase},
};
use rust_decimal::Decimal;
use uuid::Uuid;

use super::{QTY_LIMIT, bom_status_label, check_rate, item_type_label};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        production::{
            ApproveBomRequest, BomContentRequest, BomDetailResponse, BomLineRequest, BomListQuery,
            BomPhaseRequest, BomResponse, CopyBomRequest, CreateBomRequest, ReasonRequest,
            UpdateBomRequest,
        },
        purchasing::MAX_LINES_PER_REQUEST,
    },
    errors::{AppError, BOM_CYCLE, BOM_SELF_APPROVAL},
    services::{
        master_data::{check_decimal, normalize_optional_text},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const BOM_NOT_FOUND: &str = "Không tìm thấy công thức";
pub const USER_REQUIRED: &str = "Chỉ người dùng đăng nhập mới lập, gửi duyệt hoặc duyệt công thức";
pub const INVALID_OUTPUT_QTY: &str =
    "Lượng quy chiếu phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const INVALID_YIELD_RATE: &str =
    "Hiệu suất mẻ phải lớn hơn 0 và không quá 1 (vd 0.95 = 95 %), tối đa 4 chữ số thập phân";
pub const INVALID_SCRAP_RATE: &str =
    "Hao hụt phải từ 0 tới dưới 1 (vd 0.02 = 2 %), tối đa 4 chữ số thập phân";
pub const INVALID_LINE_QTY: &str =
    "Định mức phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 3 chữ số thập phân";
pub const INVALID_PERIOD: &str = "Ngày hết hiệu lực phải sau ngày bắt đầu hiệu lực";
pub const INVALID_PHASE_CODE: &str = "Mã pha chỉ gồm chữ cái không dấu, số và . _ - (bắt đầu \
     bằng chữ hoặc số, tối đa 10 ký tự)";
pub const INVALID_PROCESS_DOC: &str = "Mô tả quy trình sản xuất không hợp lệ";
pub const PROCESS_DOC_TOO_LARGE: &str = "Mô tả quy trình sản xuất quá dài";
pub const LINES_REQUIRED: &str = "Công thức phải có ít nhất một dòng thành phần";
pub const TOO_MANY_PHASES: &str = "Công thức tối đa 50 pha";
pub const TOO_MANY_LINES: &str = "Công thức tối đa 500 dòng";
pub const REASON_REQUIRED: &str = "Vui lòng nhập lý do trả lại (tối đa 1000 ký tự)";
pub const NOT_SUBMITTED: &str = "Công thức chưa được gửi duyệt";
pub const BOM_STALE: &str =
    "Công thức vừa được người khác sửa; tải bản mới rồi sửa lại để không ghi đè";
pub const ALREADY_SUBMITTED: &str = "Công thức đã gửi duyệt, đang chờ duyệt";

const MAX_PHASES: usize = 50;
const PHASE_CODE_MAX_CHARS: usize = 10;
const PROCESS_DOC_MAX_BYTES: usize = 200_000;

#[derive(Debug, Clone, Copy)]
enum Op {
    Edit,
    Delete,
    Submit,
    Approve,
    Reject,
    Obsolete,
    Copy,
}

fn wrong_status(op: Op, status: BomStatus) -> AppError {
    let label = bom_status_label(status);
    AppError::Conflict(match op {
        Op::Edit | Op::Submit => {
            format!("Chỉ sửa / gửi duyệt được công thức nháp (công thức ở trạng thái {label})")
        }
        Op::Delete => format!("Chỉ xoá được công thức nháp (công thức ở trạng thái {label})"),
        Op::Approve | Op::Reject => {
            format!(
                "Chỉ duyệt / trả lại được công thức nháp đã gửi (công thức ở trạng thái {label})"
            )
        }
        Op::Obsolete => {
            format!("Chỉ ngưng được công thức đang dùng (công thức ở trạng thái {label})")
        }
        Op::Copy => format!("Không chép được công thức (ở trạng thái {label})"),
    })
}

pub fn problem_message(p: &BomProblem) -> String {
    use BomProblem::*;
    match p {
        ItemNotFound => "hàng ra không tồn tại".into(),
        ItemNotUsable => "hàng ra đang tắt hoặc không quản lý tồn kho".into(),
        OutputTypeNotAllowed(t) => format!(
            "loại sản xuất này không ra được hàng loại {}",
            item_type_label(*t)
        ),
        UomNotUsable => "đơn vị của lượng quy chiếu không dùng được cho hàng ra".into(),
        FactorTooPrecise => {
            "đơn vị quá nhỏ so với đơn vị chính (hệ số quy đổi quá 6 chữ số thập phân)".into()
        }
        NoLines => LINES_REQUIRED.to_lowercase(),
        PhasesNotAllowed => "công thức chiết rót – đóng gói không chia pha".into(),
        DuplicatePhaseCode(c) => format!("mã pha {c} bị trùng"),
        PhaseRequired { line } => format!("dòng {line}: công thức pha chế phải gắn pha"),
        PhaseNotFound { line, code } => format!("dòng {line}: không có pha {code}"),
        EmptyPhase(c) => format!("pha {c} chưa có dòng thành phần nào"),
        ComponentNotFound { line } => format!("dòng {line}: hàng thành phần không tồn tại"),
        ComponentInactive { line } => format!("dòng {line}: hàng thành phần đang tắt"),
        ComponentTypeNotAllowed { line, item_type } => format!(
            "dòng {line}: loại sản xuất này không dùng hàng loại {} làm thành phần",
            item_type_label(*item_type)
        ),
        ComponentIsOutput { line } => format!("dòng {line}: thành phần trùng hàng ra"),
        LineUomNotUsable { line } => format!(
            "dòng {line}: đơn vị tính không dùng được cho hàng này (chỉ đơn vị chính, đơn vị \
             cùng nhóm hoặc đơn vị đã khai báo quy đổi)"
        ),
        LineFactorTooPrecise { line } => {
            format!("dòng {line}: đơn vị quá nhỏ (hệ số quy đổi quá 6 chữ số thập phân)")
        }
        NoSemiFinished => {
            "công thức chiết rót – đóng gói phải có ít nhất một dòng bán thành phẩm".into()
        }
    }
}

fn overlap_message(boms: &[BomRecord]) -> String {
    let versions = boms
        .iter()
        .map(|b| {
            format!(
                "v{} (hiệu lực từ {})",
                b.version,
                b.effective_from.format("%d/%m/%Y")
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "Ngày bắt đầu hiệu lực phải sau ngày bắt đầu của công thức đang dùng: {versions}; \
         chọn ngày muộn hơn hoặc ngưng các bản đó"
    )
}

fn map_write<T>(written: BomWrite<T>, op: Op) -> Result<T, AppError> {
    match written {
        BomWrite::Done(v) => Ok(v),
        BomWrite::NotFound => Err(AppError::NotFound(BOM_NOT_FOUND.into())),
        BomWrite::WrongStatus(s) => Err(wrong_status(op, s)),
        BomWrite::Stale => Err(AppError::Stale(BOM_STALE.into())),
        BomWrite::Rejected(problems) => Err(AppError::Validation(
            problems
                .iter()
                .map(problem_message)
                .collect::<Vec<_>>()
                .join("; "),
        )),
        BomWrite::NotSubmitted => Err(AppError::Conflict(NOT_SUBMITTED.into())),
        BomWrite::AlreadySubmitted => Err(AppError::Conflict(ALREADY_SUBMITTED.into())),
        BomWrite::SelfApproval => Err(AppError::Conflict(BOM_SELF_APPROVAL.into())),
        BomWrite::Overlap(boms) => Err(AppError::Conflict(overlap_message(&boms))),
        BomWrite::Cycle => Err(AppError::Validation(BOM_CYCLE.into())),
        BomWrite::InvalidPeriod => Err(AppError::Validation(INVALID_PERIOD.into())),
    }
}

fn user_id(actor: &Actor) -> Result<Uuid, AppError> {
    actor
        .user_id()
        .ok_or_else(|| AppError::Forbidden(USER_REQUIRED.into()))
}

fn phase_code(code: &str) -> Result<String, AppError> {
    let code = code.trim().to_ascii_uppercase();
    let mut chars = code.chars();
    let valid = !code.is_empty()
        && code.chars().count() <= PHASE_CODE_MAX_CHARS
        && chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !valid {
        return Err(AppError::Validation(INVALID_PHASE_CODE.into()));
    }
    Ok(code)
}

fn phase(req: BomPhaseRequest) -> Result<NewBomPhase, AppError> {
    Ok(NewBomPhase {
        code: phase_code(&req.code)?,
    })
}

fn process_doc(doc: Option<serde_json::Value>) -> Result<Option<serde_json::Value>, AppError> {
    let Some(doc) = doc else {
        return Ok(None);
    };
    if doc.get("type").and_then(serde_json::Value::as_str) != Some("doc") {
        return Err(AppError::Validation(INVALID_PROCESS_DOC.into()));
    }
    let has_content = match doc.get("content") {
        None => false,
        Some(serde_json::Value::Array(nodes)) => !nodes.is_empty(),
        Some(_) => return Err(AppError::Validation(INVALID_PROCESS_DOC.into())),
    };
    if serde_json::to_vec(&doc).map_or(usize::MAX, |b| b.len()) > PROCESS_DOC_MAX_BYTES {
        return Err(AppError::Validation(PROCESS_DOC_TOO_LARGE.into()));
    }
    Ok(has_content.then_some(doc))
}

fn line(req: BomLineRequest) -> Result<NewBomLine, AppError> {
    Ok(NewBomLine {
        phase_code: req
            .phase_code
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .map(phase_code)
            .transpose()?,
        component_item_id: req.component_item_id,
        uom_id: req.uom_id,
        qty: check_decimal(req.qty, QTY_LIMIT, INVALID_LINE_QTY)?,
        scrap_rate: check_rate(req.scrap_rate, true, false, INVALID_SCRAP_RATE)?,
        notes: req.notes.as_deref().and_then(normalize_optional_text),
    })
}

fn content(
    phases: Vec<BomPhaseRequest>,
    lines: Vec<BomLineRequest>,
    doc: Option<serde_json::Value>,
) -> Result<BomContent, AppError> {
    if lines.is_empty() {
        return Err(AppError::Validation(LINES_REQUIRED.into()));
    }
    if phases.len() > MAX_PHASES {
        return Err(AppError::Validation(TOO_MANY_PHASES.into()));
    }
    if lines.len() > MAX_LINES_PER_REQUEST {
        return Err(AppError::Validation(TOO_MANY_LINES.into()));
    }
    Ok(BomContent {
        phases: phases.into_iter().map(phase).collect::<Result<_, _>>()?,
        lines: lines.into_iter().map(line).collect::<Result<_, _>>()?,
        process_doc: process_doc(doc)?,
    })
}

fn yield_rate(value: Decimal) -> Result<Decimal, AppError> {
    check_rate(value, false, true, INVALID_YIELD_RATE)
}

pub struct BomService<R: BomRepo> {
    repo: R,
}

impl<R: BomRepo> BomService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<BomView>,
        query: BomListQuery,
    ) -> Result<Page<BomResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged.items.into_iter().map(Into::into).collect(),
            page,
            paged.total,
        ))
    }

    pub async fn get(
        &self,
        _granted: Granted<BomView>,
        id: Uuid,
    ) -> Result<BomDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(BOM_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<BomCreate>,
        actor: &Actor,
        req: CreateBomRequest,
    ) -> Result<BomDetailResponse, AppError> {
        let created_by = user_id(actor)?;
        if req.effective_to.is_some_and(|to| to <= req.effective_from) {
            return Err(AppError::Validation(INVALID_PERIOD.into()));
        }
        let bom = NewBom {
            item_id: req.item_id,
            production_type: req.production_type,
            output_qty: check_decimal(req.output_qty, QTY_LIMIT, INVALID_OUTPUT_QTY)?,
            uom_id: req.uom_id,
            yield_rate: req
                .yield_rate
                .map(yield_rate)
                .transpose()?
                .unwrap_or(Decimal::ONE),
            effective_from: req.effective_from,
            effective_to: req.effective_to,
            notes: req.notes.as_deref().and_then(normalize_optional_text),
            created_by,
            content: content(req.phases, req.lines, req.process_doc)?,
        };
        let detail = map_write(self.repo.create(bom, &actor.audit_id()).await?, Op::Edit)?;
        tracing::info!(
            actor = %actor.audit_id(), bom_id = %detail.bom.id, item = %detail.bom.item.code,
            version = detail.bom.version, "đã tạo công thức"
        );
        Ok(detail.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<BomUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateBomRequest,
    ) -> Result<BomDetailResponse, AppError> {
        let patch = BomPatch {
            output_qty: req
                .output_qty
                .map(|q| check_decimal(q, QTY_LIMIT, INVALID_OUTPUT_QTY))
                .transpose()?,
            uom_id: req.uom_id,
            yield_rate: req.yield_rate.map(yield_rate).transpose()?,
            effective_from: req.effective_from,
            effective_to: req.effective_to,
            notes: req.notes.as_deref().map(normalize_optional_text),
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let detail = map_write(
            self.repo
                .update(id, req.revision, patch, &actor.audit_id())
                .await?,
            Op::Edit,
        )?;
        tracing::info!(actor = %actor.audit_id(), bom_id = %id, "đã sửa công thức");
        Ok(detail.into())
    }

    pub async fn replace_content(
        &self,
        _granted: Granted<BomUpdate>,
        actor: &Actor,
        id: Uuid,
        req: BomContentRequest,
    ) -> Result<BomDetailResponse, AppError> {
        let content = content(req.phases, req.lines, req.process_doc)?;
        let detail = map_write(
            self.repo
                .replace_content(id, req.revision, content, &actor.audit_id())
                .await?,
            Op::Edit,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), bom_id = %id, lines = detail.lines.len(),
            "đã thay nội dung công thức"
        );
        Ok(detail.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<BomDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        map_write(self.repo.delete(id, &actor.audit_id()).await?, Op::Delete)?;
        tracing::info!(actor = %actor.audit_id(), bom_id = %id, "đã xoá công thức nháp");
        Ok(())
    }

    pub async fn submit(
        &self,
        _granted: Granted<BomUpdate>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<BomDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo.submit(id, user, &actor.audit_id()).await?,
            Op::Submit,
        )?;
        tracing::info!(actor = %actor.audit_id(), bom_id = %id, "đã gửi duyệt công thức");
        Ok(detail.into())
    }

    pub async fn approve(
        &self,
        _granted: Granted<BomApprove>,
        actor: &Actor,
        id: Uuid,
        req: ApproveBomRequest,
    ) -> Result<BomDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .approve(id, req.revision, user, &actor.audit_id())
                .await?,
            Op::Approve,
        )?;
        tracing::info!(actor = %actor.audit_id(), bom_id = %id, "đã duyệt công thức");
        Ok(detail.into())
    }

    pub async fn reject(
        &self,
        _granted: Granted<BomApprove>,
        actor: &Actor,
        id: Uuid,
        req: ReasonRequest,
    ) -> Result<BomDetailResponse, AppError> {
        let user = user_id(actor)?;
        let reason = normalize_optional_text(&req.reason)
            .ok_or_else(|| AppError::Validation(REASON_REQUIRED.into()))?;
        let detail = map_write(
            self.repo
                .reject(id, user, reason, &actor.audit_id())
                .await?,
            Op::Reject,
        )?;
        tracing::info!(actor = %actor.audit_id(), bom_id = %id, "đã trả lại công thức");
        Ok(detail.into())
    }

    pub async fn obsolete(
        &self,
        _granted: Granted<BomApprove>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<BomDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo.obsolete(id, user, &actor.audit_id()).await?,
            Op::Obsolete,
        )?;
        tracing::info!(actor = %actor.audit_id(), bom_id = %id, "đã ngưng công thức");
        Ok(detail.into())
    }

    pub async fn copy(
        &self,
        _granted: Granted<BomCreate>,
        actor: &Actor,
        id: Uuid,
        req: CopyBomRequest,
    ) -> Result<BomDetailResponse, AppError> {
        let user = user_id(actor)?;
        let detail = map_write(
            self.repo
                .copy(id, req.effective_from, user, &actor.audit_id())
                .await?,
            Op::Copy,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), from = %id, bom_id = %detail.bom.id,
            version = detail.bom.version, "đã chép công thức sang version mới"
        );
        Ok(detail.into())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::{item::ItemType, production::BomDetail},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, bom::BomFilter},
    };
    use serde_json::json;

    use super::*;

    #[derive(Default)]
    struct FakeBoms {
        created: Mutex<Vec<NewBom>>,
        result: Option<BomWrite<()>>,
    }

    impl FakeBoms {
        fn answer<T>(&self) -> BomWrite<T> {
            match self.result.clone().unwrap_or(BomWrite::NotFound) {
                BomWrite::Done(()) => panic!("fake không dựng chi tiết công thức"),
                BomWrite::NotFound => BomWrite::NotFound,
                BomWrite::WrongStatus(s) => BomWrite::WrongStatus(s),
                BomWrite::Stale => BomWrite::Stale,
                BomWrite::Rejected(p) => BomWrite::Rejected(p),
                BomWrite::NotSubmitted => BomWrite::NotSubmitted,
                BomWrite::AlreadySubmitted => BomWrite::AlreadySubmitted,
                BomWrite::SelfApproval => BomWrite::SelfApproval,
                BomWrite::Overlap(o) => BomWrite::Overlap(o),
                BomWrite::Cycle => BomWrite::Cycle,
                BomWrite::InvalidPeriod => BomWrite::InvalidPeriod,
            }
        }
    }

    impl BomRepo for FakeBoms {
        async fn list(&self, _: &BomFilter, _: PageRequest) -> Result<Paged<BomRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<BomDetail>, RepoError> {
            Ok(None)
        }
        async fn create(&self, bom: NewBom, _: &str) -> Result<BomWrite<BomDetail>, RepoError> {
            self.created.lock().unwrap().push(bom);
            Ok(self.answer())
        }
        async fn update(
            &self,
            _: Uuid,
            _: i32,
            _: BomPatch,
            _: &str,
        ) -> Result<BomWrite<BomDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn replace_content(
            &self,
            _: Uuid,
            _: i32,
            _: BomContent,
            _: &str,
        ) -> Result<BomWrite<BomDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<BomWrite<()>, RepoError> {
            Ok(self.answer())
        }
        async fn submit(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<BomWrite<BomDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn approve(
            &self,
            _: Uuid,
            _: i32,
            _: Uuid,
            _: &str,
        ) -> Result<BomWrite<BomDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn reject(
            &self,
            _: Uuid,
            _: Uuid,
            _: String,
            _: &str,
        ) -> Result<BomWrite<BomDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn obsolete(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<BomWrite<BomDetail>, RepoError> {
            Ok(self.answer())
        }
        async fn copy(
            &self,
            _: Uuid,
            _: chrono::NaiveDate,
            _: Uuid,
            _: &str,
        ) -> Result<BomWrite<BomDetail>, RepoError> {
            Ok(self.answer())
        }
    }

    fn user() -> Actor {
        Actor::user(Uuid::now_v7(), [])
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn validation(err: AppError) -> String {
        match err {
            AppError::Validation(m) => m,
            other => panic!("cần 422, nhận {other:?}"),
        }
    }

    fn body(extra: serde_json::Value) -> CreateBomRequest {
        let mut base = json!({
            "item_id": Uuid::now_v7(),
            "production_type": "COMPOUNDING",
            "output_qty": "100",
            "effective_from": "2026-12-01",
            "phases": [{"code": " a "}],
            "lines": [{"phase_code": "a", "component_item_id": Uuid::now_v7(), "qty": "30",
                       "scrap_rate": "0.02"}],
        });
        base.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        serde_json::from_value(base).unwrap()
    }

    #[tokio::test]
    async fn create_checks_numbers_codes_and_period() {
        let svc = BomService::new(FakeBoms::default());
        let actor = user();
        for (extra, message) in [
            (json!({"output_qty": "0"}), INVALID_OUTPUT_QTY),
            (json!({"yield_rate": "1.01"}), INVALID_YIELD_RATE),
            (json!({"yield_rate": "0"}), INVALID_YIELD_RATE),
            (json!({"effective_to": "2026-12-01"}), INVALID_PERIOD),
            (json!({"lines": []}), LINES_REQUIRED),
            (json!({"phases": [{"code": "A B"}]}), INVALID_PHASE_CODE),
            (json!({"process_doc": {"type": "p"}}), INVALID_PROCESS_DOC),
            (
                json!({"process_doc": {"type": "doc", "content": "x"}}),
                INVALID_PROCESS_DOC,
            ),
            (
                json!({"process_doc": {"type": "doc", "content": [
                    {"type": "paragraph", "content": [
                        {"type": "text", "text": "x".repeat(200_001)}
                    ]}
                ]}}),
                PROCESS_DOC_TOO_LARGE,
            ),
            (
                json!({"lines": [{"component_item_id": Uuid::now_v7(), "qty": "1",
                                  "scrap_rate": "1"}]}),
                INVALID_SCRAP_RATE,
            ),
            (
                json!({"lines": [{"component_item_id": Uuid::now_v7(), "qty": "0.0001"}]}),
                INVALID_LINE_QTY,
            ),
        ] {
            let err = svc
                .create(grant(), &actor, body(extra.clone()))
                .await
                .unwrap_err();
            assert_eq!(validation(err), message, "{extra}");
        }
        assert!(svc.repo.created.lock().unwrap().is_empty());

        let _ = svc.create(grant(), &actor, body(json!({}))).await;
        {
            let created = svc.repo.created.lock().unwrap();
            let bom = &created[0];
            assert_eq!(bom.yield_rate, Decimal::ONE);
            assert_eq!(bom.content.phases[0].code, "A");
            assert_eq!(bom.content.process_doc, None);
            assert_eq!(bom.content.lines[0].phase_code.as_deref(), Some("A"));
            assert_eq!(bom.content.lines[0].scrap_rate.to_string(), "0.02");
        }

        let doc = json!({"type": "doc", "content": [
            {"type": "paragraph", "content": [{"type": "text", "text": "Khuấy 70 °C"}]}
        ]});
        let _ = svc
            .create(grant(), &actor, body(json!({"process_doc": doc.clone()})))
            .await;
        let _ = svc
            .create(
                grant(),
                &actor,
                body(json!({"process_doc": {"type": "doc", "content": []}})),
            )
            .await;
        let created = svc.repo.created.lock().unwrap();
        assert_eq!(created[1].content.process_doc, Some(doc));
        assert_eq!(created[2].content.process_doc, None);
    }

    #[tokio::test]
    async fn problems_and_states_map_to_vietnamese() {
        let with = |result| {
            BomService::new(FakeBoms {
                result: Some(result),
                ..Default::default()
            })
        };
        let actor = user();
        let id = Uuid::now_v7();
        let m = validation(
            with(BomWrite::Rejected(vec![
                BomProblem::PhaseRequired { line: 2 },
                BomProblem::ComponentTypeNotAllowed {
                    line: 3,
                    item_type: ItemType::Packaging,
                },
                BomProblem::NoSemiFinished,
            ]))
            .submit(grant(), &actor, id)
            .await
            .unwrap_err(),
        );
        assert_eq!(
            m,
            "dòng 2: công thức pha chế phải gắn pha; dòng 3: loại sản xuất này không dùng hàng \
             loại bao bì làm thành phần; công thức chiết rót – đóng gói phải có ít nhất một dòng \
             bán thành phẩm"
        );
        assert!(matches!(
            with(BomWrite::SelfApproval).approve(grant(), &actor, id, ApproveBomRequest { revision: 1 }).await,
            Err(AppError::Conflict(m)) if m == BOM_SELF_APPROVAL
        ));
        assert!(matches!(
            with(BomWrite::Stale).approve(grant(), &actor, id, ApproveBomRequest { revision: 1 }).await,
            Err(AppError::Stale(m)) if m == BOM_STALE
        ));
        let content = serde_json::from_value(json!({
            "revision": 3,
            "lines": [{"component_item_id": Uuid::now_v7(), "qty": "1"}],
        }))
        .unwrap();
        assert!(matches!(
            with(BomWrite::Stale).replace_content(grant(), &actor, id, content).await,
            Err(AppError::Stale(m)) if m == BOM_STALE
        ));
        assert!(
            serde_json::from_value::<UpdateBomRequest>(json!({"output_qty": "1"})).is_err(),
            "sửa công thức phải gửi kèm số phiên bản"
        );
        assert!(matches!(
            with(BomWrite::Cycle).submit(grant(), &actor, id).await,
            Err(AppError::Validation(m)) if m == BOM_CYCLE
        ));
        assert!(matches!(
            with(BomWrite::WrongStatus(BomStatus::Active)).delete(grant(), &actor, id).await,
            Err(AppError::Conflict(m)) if m.ends_with("(công thức ở trạng thái đang dùng)")
        ));
        let reason = ReasonRequest { reason: " ".into() };
        assert_eq!(
            validation(
                with(BomWrite::NotSubmitted)
                    .reject(grant(), &actor, id, reason)
                    .await
                    .unwrap_err()
            ),
            REASON_REQUIRED
        );
    }
}
