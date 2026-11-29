use domain::{
    entities::item::ConversionRejection,
    permissions::{ItemCreate as ItemCreatePermission, ItemDelete, ItemUpdate, ItemView},
    repositories::item::{ConversionWrite, ItemCreate, ItemDeletion, ItemPatch, ItemRepo, NewItem},
};
use uuid::Uuid;

use super::{ITEM_CODE_MAX_CHARS, ITEM_NAME_MAX_CHARS, check_positive_decimal};
use crate::{
    authz::{Actor, Granted},
    dto::{
        item::{
            ConversionResponse, CreateItemRequest, ItemDetailResponse, ItemListQuery, ItemResponse,
            PutConversionRequest, UpdateItemRequest,
        },
        pagination::Page,
    },
    errors::{AppError, UNTRACKED_NO_LOT_QC, UOM_NOT_FOUND},
    media::PublicUrls,
    services::{
        master_data::{normalize_code, normalize_name, normalize_optional_text},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const ITEM_NOT_FOUND: &str = "Không tìm thấy hàng hoá";
pub const ITEM_NAME_REQUIRED: &str = "Vui lòng nhập tên hàng hoá (tối đa 255 ký tự)";
pub const BASE_UOM_NOT_FOUND: &str = "Đơn vị tính không tồn tại";
pub const UOM_INACTIVE: &str = "Đơn vị tính đang tắt; hãy bật lại hoặc chọn đơn vị khác";
pub const ITEM_REFERENCED: &str = "Hàng hoá đã được sử dụng; hãy tắt thay vì xoá";
pub const INVALID_FACTOR: &str =
    "Hệ số quy đổi phải lớn hơn 0, tối đa 12 chữ số phần nguyên và 6 chữ số thập phân";
pub const CONVERSION_SAME_AS_BASE: &str =
    "Đơn vị chính luôn có hệ số 1; không cần khai báo quy đổi";
pub const CONVERSION_SAME_DIMENSION: &str = "Đơn vị cùng nhóm với đơn vị chính được hệ thống tự \
     quy đổi theo tỉ lệ chuẩn; không cần khai báo";
pub const CONVERSION_NOT_FOUND: &str = "Hàng hoá chưa khai báo quy đổi cho đơn vị này";

/// Hàng hoá và bảng quy đổi của nó. Đơn vị chính không đổi sau khi tạo: tồn kho và chứng từ
/// đều lưu theo đơn vị này.
pub struct ItemService<R: ItemRepo> {
    repo: R,
    /// Dựng URL ảnh chính (bucket public).
    urls: PublicUrls,
}

impl<R: ItemRepo> ItemService<R> {
    pub fn new(repo: R, urls: PublicUrls) -> Self {
        Self { repo, urls }
    }

    pub async fn list(
        &self,
        _granted: Granted<ItemView>,
        query: ItemListQuery,
    ) -> Result<Page<ItemResponse>, AppError> {
        let (filter, page) = query.into_filter();
        let paged = self.repo.list(&filter, page).await?;
        Ok(Page::new(
            paged
                .items
                .into_iter()
                .map(|r| ItemResponse::new(r, &self.urls))
                .collect(),
            page,
            paged.total,
        ))
    }

    /// Kèm `units`: mọi đơn vị nhập số lượng được cho hàng hoá này.
    pub async fn get(
        &self,
        _granted: Granted<ItemView>,
        id: Uuid,
    ) -> Result<ItemDetailResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(|d| ItemDetailResponse::new(d, &self.urls))
            .ok_or_else(|| AppError::NotFound(ITEM_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<ItemCreatePermission>,
        actor: &Actor,
        req: CreateItemRequest,
    ) -> Result<ItemResponse, AppError> {
        let is_stock_tracked = req.is_stock_tracked.unwrap_or(true);
        // Không nhập kho (vd nước RO) → không có lô, không kiểm nhập: mặc định tắt, gửi bật → 422.
        let (is_lot_managed, requires_qc) = if is_stock_tracked {
            (
                req.is_lot_managed.unwrap_or(true),
                req.requires_qc.unwrap_or(true),
            )
        } else if req.is_lot_managed == Some(true) || req.requires_qc == Some(true) {
            return Err(AppError::Validation(UNTRACKED_NO_LOT_QC.into()));
        } else {
            (false, false)
        };
        let item = NewItem {
            code: normalize_code(&req.code, ITEM_CODE_MAX_CHARS)?,
            name: normalize_name(&req.name, ITEM_NAME_MAX_CHARS, ITEM_NAME_REQUIRED)?,
            alias: req.alias.as_deref().and_then(normalize_optional_text),
            item_type: req.item_type,
            base_uom_id: req.base_uom_id,
            is_lot_managed,
            requires_qc,
            is_stock_tracked,
        };
        let record = match self.repo.create(item, &actor.audit_id()).await? {
            ItemCreate::Done(record) => *record,
            // Đơn vị chính nằm trong body → lỗi dữ liệu gửi lên.
            ItemCreate::UomNotFound => {
                return Err(AppError::Validation(BASE_UOM_NOT_FOUND.into()));
            }
            ItemCreate::UomInactive => return Err(AppError::Conflict(UOM_INACTIVE.into())),
        };
        tracing::info!(actor = %actor.audit_id(), item_id = %record.id, "đã tạo hàng hoá");
        Ok(ItemResponse::new(record, &self.urls))
    }

    pub async fn update(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateItemRequest,
    ) -> Result<ItemResponse, AppError> {
        let patch = ItemPatch {
            code: req
                .code
                .as_deref()
                .map(|c| normalize_code(c, ITEM_CODE_MAX_CHARS))
                .transpose()?,
            name: req
                .name
                .as_deref()
                .map(|n| normalize_name(n, ITEM_NAME_MAX_CHARS, ITEM_NAME_REQUIRED))
                .transpose()?,
            // "" → xoá tên gọi khác.
            alias: req.alias.as_deref().map(normalize_optional_text),
            item_type: req.item_type,
            is_lot_managed: req.is_lot_managed,
            requires_qc: req.requires_qc,
            is_active: req.is_active,
        };
        if patch.code.is_none()
            && patch.name.is_none()
            && patch.alias.is_none()
            && patch.item_type.is_none()
            && patch.is_lot_managed.is_none()
            && patch.requires_qc.is_none()
            && patch.is_active.is_none()
        {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }

        let record = self
            .repo
            .update(id, patch, &actor.audit_id())
            .await?
            .ok_or_else(|| AppError::NotFound(ITEM_NOT_FOUND.into()))?;
        tracing::info!(actor = %actor.audit_id(), item_id = %id, "đã sửa hàng hoá");
        Ok(ItemResponse::new(record, &self.urls))
    }

    /// Xoá kèm các dòng quy đổi, danh sách NCC, ảnh và tài liệu (object xoá sau qua job).
    pub async fn delete(
        &self,
        _granted: Granted<ItemDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        match self.repo.delete(id, &actor.audit_id()).await? {
            ItemDeletion::Deleted => {}
            ItemDeletion::NotFound => return Err(AppError::NotFound(ITEM_NOT_FOUND.into())),
            ItemDeletion::Referenced => return Err(AppError::Conflict(ITEM_REFERENCED.into())),
        }
        tracing::info!(actor = %actor.audit_id(), item_id = %id, "đã xoá hàng hoá");
        Ok(())
    }

    /// Thêm hoặc sửa hệ số quy đổi. Trả về `(dòng quy đổi, có_thêm_mới)`.
    pub async fn put_conversion(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        uom_id: Uuid,
        req: PutConversionRequest,
    ) -> Result<(ConversionResponse, bool), AppError> {
        let factor = check_positive_decimal(req.factor_to_base, INVALID_FACTOR)?;
        let written = self
            .repo
            .put_conversion(item_id, uom_id, factor, &actor.audit_id())
            .await?;
        let (record, created) = match written {
            ConversionWrite::Done { record, created } => (record, created),
            ConversionWrite::ItemNotFound => {
                return Err(AppError::NotFound(ITEM_NOT_FOUND.into()));
            }
            ConversionWrite::UomNotFound => return Err(AppError::NotFound(UOM_NOT_FOUND.into())),
            ConversionWrite::UomInactive => return Err(AppError::Conflict(UOM_INACTIVE.into())),
            ConversionWrite::Rejected(ConversionRejection::SameAsBase) => {
                return Err(AppError::Validation(CONVERSION_SAME_AS_BASE.into()));
            }
            ConversionWrite::Rejected(ConversionRejection::SameDimension) => {
                return Err(AppError::Validation(CONVERSION_SAME_DIMENSION.into()));
            }
        };
        tracing::info!(
            actor = %actor.audit_id(), item_id = %item_id, uom_id = %uom_id, created,
            "đã khai báo quy đổi"
        );
        Ok((record.into(), created))
    }

    pub async fn delete_conversion(
        &self,
        _granted: Granted<ItemUpdate>,
        actor: &Actor,
        item_id: Uuid,
        uom_id: Uuid,
    ) -> Result<(), AppError> {
        if !self
            .repo
            .delete_conversion(item_id, uom_id, &actor.audit_id())
            .await?
        {
            return Err(AppError::NotFound(CONVERSION_NOT_FOUND.into()));
        }
        tracing::info!(
            actor = %actor.audit_id(), item_id = %item_id, uom_id = %uom_id, "đã xoá quy đổi"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::{str::FromStr, sync::Mutex};

    use chrono::Utc;
    use domain::{
        entities::item::{ItemDetail, ItemRecord, ItemType, UomDimension, UomRef},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, item::ItemFilter},
    };
    use rust_decimal::Decimal;

    use super::*;

    #[derive(Default)]
    struct FakeItems {
        created: Mutex<Vec<NewItem>>,
        patches: Mutex<Vec<ItemPatch>>,
        factors: Mutex<Vec<Decimal>>,
        conversion: Option<ConversionWrite>,
    }

    fn record() -> ItemRecord {
        let now = Utc::now();
        ItemRecord {
            id: Uuid::now_v7(),
            code: "NL-001".into(),
            name: "Glycerin".into(),
            alias: None,
            item_type: ItemType::RawMaterial,
            base_uom: UomRef {
                id: Uuid::now_v7(),
                code: "KG".into(),
                name: "Kilôgam".into(),
                dimension: UomDimension::Mass,
                is_active: true,
            },
            is_lot_managed: true,
            requires_qc: true,
            is_stock_tracked: true,
            is_active: true,
            primary_image: None,
            created_at: now,
            updated_at: now,
        }
    }

    impl ItemRepo for FakeItems {
        async fn list(
            &self,
            _: &ItemFilter,
            _: PageRequest,
        ) -> Result<Paged<ItemRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<ItemDetail>, RepoError> {
            Ok(None)
        }
        async fn create(&self, item: NewItem, _: &str) -> Result<ItemCreate, RepoError> {
            self.created.lock().unwrap().push(item);
            Ok(ItemCreate::Done(Box::new(record())))
        }
        async fn update(
            &self,
            _: Uuid,
            patch: ItemPatch,
            _: &str,
        ) -> Result<Option<ItemRecord>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(Some(record()))
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<ItemDeletion, RepoError> {
            Ok(ItemDeletion::Deleted)
        }
        async fn put_conversion(
            &self,
            _: Uuid,
            _: Uuid,
            factor: Decimal,
            _: &str,
        ) -> Result<ConversionWrite, RepoError> {
            self.factors.lock().unwrap().push(factor);
            Ok(self
                .conversion
                .clone()
                .unwrap_or(ConversionWrite::ItemNotFound))
        }
        async fn delete_conversion(&self, _: Uuid, _: Uuid, _: &str) -> Result<bool, RepoError> {
            Ok(false)
        }
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require::<P>().unwrap()
    }

    #[tokio::test]
    async fn create_normalizes_and_defaults_flags_to_true() {
        let svc = ItemService::new(FakeItems::default(), PublicUrls::new("https://cdn.test"));
        svc.create(
            grant(),
            &Actor::System,
            CreateItemRequest {
                code: " nl-001 ".into(),
                name: "  Glycerin ".into(),
                alias: Some("   ".into()),
                item_type: ItemType::RawMaterial,
                base_uom_id: Uuid::now_v7(),
                is_lot_managed: None,
                requires_qc: Some(false),
                is_stock_tracked: None,
            },
        )
        .await
        .unwrap();
        let created = svc.repo.created.lock().unwrap();
        let c = &created[0];
        assert_eq!(
            (c.code.as_str(), c.name.as_str(), c.alias.as_deref()),
            ("NL-001", "Glycerin", None)
        );
        assert!(c.is_lot_managed && !c.requires_qc && c.is_stock_tracked);
    }

    #[tokio::test]
    async fn untracked_items_default_to_no_lot_and_no_qc() {
        let svc = ItemService::new(FakeItems::default(), PublicUrls::new("https://cdn.test"));
        let req = |lot: Option<bool>, qc: Option<bool>| CreateItemRequest {
            code: "NL-RO".into(),
            name: "Nước RO".into(),
            alias: None,
            item_type: ItemType::RawMaterial,
            base_uom_id: Uuid::now_v7(),
            is_lot_managed: lot,
            requires_qc: qc,
            is_stock_tracked: Some(false),
        };
        svc.create(grant(), &Actor::System, req(None, Some(false)))
            .await
            .unwrap();
        {
            let created = svc.repo.created.lock().unwrap();
            let c = &created[0];
            assert!(!c.is_stock_tracked && !c.is_lot_managed && !c.requires_qc);
        }
        for (lot, qc) in [(Some(true), None), (None, Some(true))] {
            assert!(matches!(
                svc.create(grant(), &Actor::System, req(lot, qc)).await,
                Err(AppError::Validation(m)) if m == UNTRACKED_NO_LOT_QC
            ));
        }
        assert_eq!(svc.repo.created.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn update_clears_alias_and_rejects_empty_patch() {
        let svc = ItemService::new(FakeItems::default(), PublicUrls::new("https://cdn.test"));
        let req = |alias: Option<&str>| UpdateItemRequest {
            code: None,
            name: None,
            alias: alias.map(str::to_owned),
            item_type: None,
            is_lot_managed: None,
            requires_qc: None,
            is_active: None,
        };
        svc.update(grant(), &Actor::System, Uuid::now_v7(), req(Some("")))
            .await
            .unwrap();
        assert_eq!(svc.repo.patches.lock().unwrap()[0].alias, Some(None));
        assert!(matches!(
            svc.update(grant(), &Actor::System, Uuid::now_v7(), req(None)).await,
            Err(AppError::Validation(m)) if m == NOTHING_TO_UPDATE
        ));
    }

    async fn put(
        svc: &ItemService<FakeItems>,
        factor: &str,
    ) -> Result<(ConversionResponse, bool), AppError> {
        let req = PutConversionRequest {
            factor_to_base: Decimal::from_str(factor).unwrap(),
        };
        svc.put_conversion(grant(), &Actor::System, Uuid::now_v7(), Uuid::now_v7(), req)
            .await
    }

    #[tokio::test]
    async fn conversion_factor_is_checked_and_results_mapped() {
        let svc = ItemService::new(FakeItems::default(), PublicUrls::new("https://cdn.test"));
        assert!(matches!(
            put(&svc, "0").await,
            Err(AppError::Validation(m)) if m == INVALID_FACTOR
        ));
        assert!(matches!(
            put(&svc, "0.0000001").await,
            Err(AppError::Validation(m)) if m == INVALID_FACTOR
        ));
        assert!(
            svc.repo.factors.lock().unwrap().is_empty(),
            "không gọi repo"
        );
        assert!(matches!(
            put(&svc, "24.000").await,
            Err(AppError::NotFound(m)) if m == ITEM_NOT_FOUND
        ));
        assert_eq!(svc.repo.factors.lock().unwrap()[0].to_string(), "24");

        for (write, check) in [
            (
                ConversionWrite::Rejected(ConversionRejection::SameDimension),
                (|e: AppError| matches!(e, AppError::Validation(m) if m == CONVERSION_SAME_DIMENSION))
                    as fn(AppError) -> bool,
            ),
            (
                ConversionWrite::Rejected(ConversionRejection::SameAsBase),
                |e| matches!(e, AppError::Validation(m) if m == CONVERSION_SAME_AS_BASE),
            ),
            (
                ConversionWrite::UomNotFound,
                |e| matches!(e, AppError::NotFound(m) if m == UOM_NOT_FOUND),
            ),
            (
                ConversionWrite::UomInactive,
                |e| matches!(e, AppError::Conflict(m) if m == UOM_INACTIVE),
            ),
        ] {
            let svc = ItemService::new(
                FakeItems {
                    conversion: Some(write.clone()),
                    ..Default::default()
                },
                PublicUrls::new("https://cdn.test"),
            );
            let err = put(&svc, "24").await.unwrap_err();
            assert!(check(err), "{write:?}");
        }
    }

    #[tokio::test]
    async fn deleting_missing_conversion_is_not_found() {
        let svc = ItemService::new(FakeItems::default(), PublicUrls::new("https://cdn.test"));
        assert!(matches!(
            svc.delete_conversion(grant(), &Actor::System, Uuid::now_v7(), Uuid::now_v7())
                .await,
            Err(AppError::NotFound(m)) if m == CONVERSION_NOT_FOUND
        ));
    }
}
