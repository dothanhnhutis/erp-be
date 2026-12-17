use domain::{
    permissions::{CustomerCreate, CustomerDelete, CustomerUpdate, CustomerView},
    repositories::sales::{
        AddressWrite, CustomerAddressPatch, CustomerDeletion, CustomerPatch, CustomerRepo,
        NewCustomer, NewCustomerAddress,
    },
};
use uuid::Uuid;

use super::{changed_text, new_text};
use crate::{
    authz::{Actor, Granted},
    dto::{
        pagination::Page,
        sales::{
            CreateCustomerAddressRequest, CreateCustomerRequest, CustomerAddressResponse,
            CustomerListQuery, CustomerResponse, UpdateCustomerAddressRequest,
            UpdateCustomerRequest,
        },
    },
    errors::AppError,
    services::{
        master_data::{normalize_code, normalize_name},
        purchasing::{VENDOR_CODE_MAX_CHARS, vendor::normalize_email},
        user_service::NOTHING_TO_UPDATE,
    },
};

pub const CUSTOMER_NOT_FOUND: &str = "Không tìm thấy khách hàng";
pub const CUSTOMER_NAME_REQUIRED: &str = "Vui lòng nhập tên khách hàng (tối đa 255 ký tự)";
pub const CUSTOMER_HAS_DOCUMENTS: &str = "Khách hàng đã có chứng từ; hãy tắt thay vì xoá";
pub const ADDRESS_NOT_FOUND: &str = "Không tìm thấy địa chỉ của khách hàng";
pub const ADDRESS_LABEL_REQUIRED: &str = "Vui lòng nhập tên địa chỉ (tối đa 100 ký tự)";
pub const ADDRESS_REQUIRED: &str = "Vui lòng nhập địa chỉ giao hàng (tối đa 500 ký tự)";

const CUSTOMER_CODE_MAX_CHARS: usize = VENDOR_CODE_MAX_CHARS;
const CUSTOMER_NAME_MAX_CHARS: usize = 255;
const ADDRESS_LABEL_MAX_CHARS: usize = 100;
const ADDRESS_MAX_CHARS: usize = 500;

fn map_address<T>(written: AddressWrite<T>) -> Result<T, AppError> {
    match written {
        AddressWrite::Done(value) => Ok(value),
        AddressWrite::CustomerNotFound => Err(AppError::NotFound(CUSTOMER_NOT_FOUND.into())),
        AddressWrite::AddressNotFound => Err(AppError::NotFound(ADDRESS_NOT_FOUND.into())),
    }
}

fn address_label(label: &str) -> Result<String, AppError> {
    normalize_name(label, ADDRESS_LABEL_MAX_CHARS, ADDRESS_LABEL_REQUIRED)
}

fn address_text(address: &str) -> Result<String, AppError> {
    normalize_name(address, ADDRESS_MAX_CHARS, ADDRESS_REQUIRED)
}

pub struct CustomerService<R: CustomerRepo> {
    repo: R,
}

impl<R: CustomerRepo> CustomerService<R> {
    pub fn new(repo: R) -> Self {
        Self { repo }
    }

    pub async fn list(
        &self,
        _granted: Granted<CustomerView>,
        query: CustomerListQuery,
    ) -> Result<Page<CustomerResponse>, AppError> {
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
        _granted: Granted<CustomerView>,
        id: Uuid,
    ) -> Result<CustomerResponse, AppError> {
        self.repo
            .find(id)
            .await?
            .map(Into::into)
            .ok_or_else(|| AppError::NotFound(CUSTOMER_NOT_FOUND.into()))
    }

    pub async fn create(
        &self,
        _granted: Granted<CustomerCreate>,
        actor: &Actor,
        req: CreateCustomerRequest,
    ) -> Result<CustomerResponse, AppError> {
        let customer = NewCustomer {
            code: normalize_code(&req.code, CUSTOMER_CODE_MAX_CHARS)?,
            name: normalize_name(&req.name, CUSTOMER_NAME_MAX_CHARS, CUSTOMER_NAME_REQUIRED)?,
            alias: new_text(&req.alias),
            tax_code: new_text(&req.tax_code),
            address: new_text(&req.address),
            phone: new_text(&req.phone),
            email: req
                .email
                .as_deref()
                .map(normalize_email)
                .transpose()?
                .flatten(),
            contact_name: new_text(&req.contact_name),
            payment_term_days: req.payment_term_days,
            notes: new_text(&req.notes),
        };
        let record = self.repo.create(customer, &actor.audit_id()).await?;
        tracing::info!(actor = %actor.audit_id(), customer_id = %record.id, "đã tạo khách hàng");
        Ok(record.into())
    }

    pub async fn update(
        &self,
        _granted: Granted<CustomerUpdate>,
        actor: &Actor,
        id: Uuid,
        req: UpdateCustomerRequest,
    ) -> Result<CustomerResponse, AppError> {
        let patch = CustomerPatch {
            code: req
                .code
                .as_deref()
                .map(|c| normalize_code(c, CUSTOMER_CODE_MAX_CHARS))
                .transpose()?,
            name: req
                .name
                .as_deref()
                .map(|n| normalize_name(n, CUSTOMER_NAME_MAX_CHARS, CUSTOMER_NAME_REQUIRED))
                .transpose()?,
            alias: changed_text(&req.alias),
            tax_code: changed_text(&req.tax_code),
            address: changed_text(&req.address),
            phone: changed_text(&req.phone),
            email: req
                .email
                .as_ref()
                .map(|e| normalize_email(e.as_deref().unwrap_or_default()))
                .transpose()?,
            contact_name: changed_text(&req.contact_name),
            payment_term_days: req.payment_term_days,
            notes: changed_text(&req.notes),
            is_active: req.is_active,
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let record = self
            .repo
            .update(id, patch, &actor.audit_id())
            .await?
            .ok_or_else(|| AppError::NotFound(CUSTOMER_NOT_FOUND.into()))?;
        tracing::info!(actor = %actor.audit_id(), customer_id = %id, "đã sửa khách hàng");
        Ok(record.into())
    }

    pub async fn delete(
        &self,
        _granted: Granted<CustomerDelete>,
        actor: &Actor,
        id: Uuid,
    ) -> Result<(), AppError> {
        match self.repo.delete(id, &actor.audit_id()).await? {
            CustomerDeletion::Deleted => {}
            CustomerDeletion::NotFound => {
                return Err(AppError::NotFound(CUSTOMER_NOT_FOUND.into()));
            }
            CustomerDeletion::HasDocuments => {
                return Err(AppError::Conflict(CUSTOMER_HAS_DOCUMENTS.into()));
            }
        }
        tracing::info!(actor = %actor.audit_id(), customer_id = %id, "đã xoá khách hàng");
        Ok(())
    }

    pub async fn list_addresses(
        &self,
        _granted: Granted<CustomerView>,
        customer_id: Uuid,
    ) -> Result<Vec<CustomerAddressResponse>, AppError> {
        let addresses = self
            .repo
            .list_addresses(customer_id)
            .await?
            .ok_or_else(|| AppError::NotFound(CUSTOMER_NOT_FOUND.into()))?;
        Ok(addresses.into_iter().map(Into::into).collect())
    }

    pub async fn add_address(
        &self,
        _granted: Granted<CustomerUpdate>,
        actor: &Actor,
        customer_id: Uuid,
        req: CreateCustomerAddressRequest,
    ) -> Result<CustomerAddressResponse, AppError> {
        let address = NewCustomerAddress {
            label: address_label(&req.label)?,
            address: address_text(&req.address)?,
            contact_name: new_text(&req.contact_name),
            phone: new_text(&req.phone),
            is_default: req.is_default,
        };
        let record = map_address(
            self.repo
                .add_address(customer_id, address, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), customer_id = %customer_id, address_id = %record.id,
            "đã thêm địa chỉ giao hàng của khách"
        );
        Ok(record.into())
    }

    pub async fn update_address(
        &self,
        _granted: Granted<CustomerUpdate>,
        actor: &Actor,
        customer_id: Uuid,
        address_id: Uuid,
        req: UpdateCustomerAddressRequest,
    ) -> Result<CustomerAddressResponse, AppError> {
        let patch = CustomerAddressPatch {
            label: req.label.as_deref().map(address_label).transpose()?,
            address: req.address.as_deref().map(address_text).transpose()?,
            contact_name: changed_text(&req.contact_name),
            phone: changed_text(&req.phone),
            is_default: req.is_default,
        };
        if patch.is_empty() {
            return Err(AppError::Validation(NOTHING_TO_UPDATE.into()));
        }
        let record = map_address(
            self.repo
                .update_address(customer_id, address_id, patch, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), customer_id = %customer_id, address_id = %address_id,
            "đã sửa địa chỉ giao hàng của khách"
        );
        Ok(record.into())
    }

    pub async fn delete_address(
        &self,
        _granted: Granted<CustomerUpdate>,
        actor: &Actor,
        customer_id: Uuid,
        address_id: Uuid,
    ) -> Result<(), AppError> {
        map_address(
            self.repo
                .delete_address(customer_id, address_id, &actor.audit_id())
                .await?,
        )?;
        tracing::info!(
            actor = %actor.audit_id(), customer_id = %customer_id, address_id = %address_id,
            "đã xoá địa chỉ giao hàng của khách"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use domain::{
        entities::customer::{CustomerAddressRecord, CustomerRecord},
        pagination::{PageRequest, Paged},
        repositories::{RepoError, sales::CustomerFilter},
    };
    use serde_json::{Value, json};

    use super::*;
    use crate::services::purchasing::vendor::INVALID_EMAIL;

    #[derive(Default)]
    struct FakeCustomers {
        created: Mutex<Vec<NewCustomer>>,
        patches: Mutex<Vec<CustomerPatch>>,
        address_patches: Mutex<Vec<CustomerAddressPatch>>,
        deletion: Option<CustomerDeletion>,
    }

    impl CustomerRepo for FakeCustomers {
        async fn list(
            &self,
            _: &CustomerFilter,
            _: PageRequest,
        ) -> Result<Paged<CustomerRecord>, RepoError> {
            Ok(Paged {
                items: vec![],
                total: 0,
            })
        }
        async fn find(&self, _: Uuid) -> Result<Option<CustomerRecord>, RepoError> {
            Ok(None)
        }
        async fn create(&self, c: NewCustomer, _: &str) -> Result<CustomerRecord, RepoError> {
            self.created.lock().unwrap().push(c);
            Err(RepoError::NotFound)
        }
        async fn update(
            &self,
            _: Uuid,
            patch: CustomerPatch,
            _: &str,
        ) -> Result<Option<CustomerRecord>, RepoError> {
            self.patches.lock().unwrap().push(patch);
            Ok(None)
        }
        async fn delete(&self, _: Uuid, _: &str) -> Result<CustomerDeletion, RepoError> {
            Ok(self.deletion.unwrap_or(CustomerDeletion::Deleted))
        }
        async fn list_addresses(
            &self,
            _: Uuid,
        ) -> Result<Option<Vec<CustomerAddressRecord>>, RepoError> {
            Ok(None)
        }
        async fn add_address(
            &self,
            _: Uuid,
            _: NewCustomerAddress,
            _: &str,
        ) -> Result<AddressWrite<CustomerAddressRecord>, RepoError> {
            Ok(AddressWrite::CustomerNotFound)
        }
        async fn update_address(
            &self,
            _: Uuid,
            _: Uuid,
            patch: CustomerAddressPatch,
            _: &str,
        ) -> Result<AddressWrite<CustomerAddressRecord>, RepoError> {
            self.address_patches.lock().unwrap().push(patch);
            Ok(AddressWrite::AddressNotFound)
        }
        async fn delete_address(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
        ) -> Result<AddressWrite<()>, RepoError> {
            Ok(AddressWrite::AddressNotFound)
        }
    }

    fn grant<P: domain::permissions::Permission>() -> Granted<P> {
        Actor::System.require().unwrap()
    }

    fn parse<T: serde::de::DeserializeOwned>(body: Value) -> T {
        serde_json::from_value(body).unwrap()
    }

    #[tokio::test]
    async fn create_normalizes_code_text_and_email() {
        let svc = CustomerService::new(FakeCustomers::default());
        let _ = svc
            .create(
                grant(),
                &Actor::System,
                parse(json!({
                    "code": " kh-01 ", "name": "  Nhà thuốc A ", "alias": "  ",
                    "email": " Mua@NhaThuoc.VN ", "payment_term_days": 30
                })),
            )
            .await;
        {
            let created = svc.repo.created.lock().unwrap();
            assert_eq!(created[0].code, "KH-01");
            assert_eq!(created[0].name, "Nhà thuốc A");
            assert_eq!(created[0].alias, None);
            assert_eq!(created[0].email.as_deref(), Some("mua@nhathuoc.vn"));
            assert_eq!(created[0].payment_term_days, Some(30));
        }
        let err = svc
            .create(
                grant(),
                &Actor::System,
                parse(json!({"code": "KH", "name": "A", "email": "khong-phai-email"})),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == INVALID_EMAIL));
    }

    #[tokio::test]
    async fn patch_clears_with_null_or_blank_and_rejects_empty() {
        let svc = CustomerService::new(FakeCustomers::default());
        let id = Uuid::now_v7();
        let err = svc
            .update(grant(), &Actor::System, id, parse(json!({})))
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Validation(m) if m == NOTHING_TO_UPDATE));

        let err = svc
            .update(
                grant(),
                &Actor::System,
                id,
                parse(json!({"email": null, "phone": " ", "payment_term_days": null})),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == CUSTOMER_NOT_FOUND));
        assert_eq!(
            svc.repo.patches.lock().unwrap()[0],
            CustomerPatch {
                email: Some(None),
                phone: Some(None),
                payment_term_days: Some(None),
                ..Default::default()
            }
        );
    }

    #[tokio::test]
    async fn customer_with_documents_is_a_conflict_that_suggests_turning_off() {
        let svc = CustomerService::new(FakeCustomers {
            deletion: Some(CustomerDeletion::HasDocuments),
            ..Default::default()
        });
        let err = svc
            .delete(grant(), &Actor::System, Uuid::now_v7())
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::Conflict(m) if m.contains("hãy tắt")));
    }

    #[tokio::test]
    async fn addresses_need_label_and_text() {
        let svc = CustomerService::new(FakeCustomers::default());
        let (customer, address) = (Uuid::now_v7(), Uuid::now_v7());
        for (body, message) in [
            (
                json!({"label": " ", "address": "1 Lê Lợi"}),
                ADDRESS_LABEL_REQUIRED,
            ),
            (json!({"label": "Kho", "address": "  "}), ADDRESS_REQUIRED),
        ] {
            let err = svc
                .add_address(grant(), &Actor::System, customer, parse(body))
                .await
                .unwrap_err();
            assert!(
                matches!(&err, AppError::Validation(m) if m == message),
                "{err:?}"
            );
        }
        let err = svc
            .update_address(
                grant(),
                &Actor::System,
                customer,
                address,
                parse(json!({"is_default": true})),
            )
            .await
            .unwrap_err();
        assert!(matches!(&err, AppError::NotFound(m) if m == ADDRESS_NOT_FOUND));
        assert_eq!(
            svc.repo.address_patches.lock().unwrap()[0].is_default,
            Some(true)
        );
    }
}
