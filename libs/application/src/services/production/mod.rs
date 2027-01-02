pub mod bom;
pub mod dossier;
pub mod order;
pub mod plan;
pub mod weighing;

use domain::entities::{
    item::ItemType,
    production::{BomStatus, ProductionType},
};
use rust_decimal::Decimal;

use crate::{
    errors::AppError,
    services::master_data::{DecimalLimit, check_decimal},
};

pub(crate) const QTY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 3,
    int_digits: 12,
    allow_zero: false,
};

pub(crate) const BASE_QTY_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
    int_digits: 12,
    allow_zero: false,
};

pub(crate) const BASE_QTY_OR_ZERO: DecimalLimit = DecimalLimit {
    allow_zero: true,
    ..BASE_QTY_LIMIT
};

pub(crate) fn check_rate(
    value: Decimal,
    allow_zero: bool,
    allow_one: bool,
    message: &str,
) -> Result<Decimal, AppError> {
    let value = check_decimal(
        value,
        DecimalLimit {
            max_scale: 4,
            int_digits: 1,
            allow_zero,
        },
        message,
    )?;
    let ok = if allow_one {
        value <= Decimal::ONE
    } else {
        value < Decimal::ONE
    };
    if !ok {
        return Err(AppError::Validation(message.into()));
    }
    Ok(value)
}

pub(crate) fn item_type_label(t: ItemType) -> &'static str {
    match t {
        ItemType::RawMaterial => "nguyên liệu",
        ItemType::Packaging => "bao bì",
        ItemType::FinishedGood => "thành phẩm",
        ItemType::SemiFinished => "bán thành phẩm",
        ItemType::Solvent => "dung môi",
    }
}

pub(crate) fn production_type_label(t: ProductionType) -> &'static str {
    match t {
        ProductionType::Compounding => "pha chế",
        ProductionType::Packaging => "chiết rót – đóng gói",
    }
}

pub(crate) fn bom_status_label(s: BomStatus) -> &'static str {
    match s {
        BomStatus::Draft => "nháp",
        BomStatus::Active => "đang dùng",
        BomStatus::Obsolete => "ngưng dùng",
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn rates_respect_open_and_closed_ends() {
        let d = |s: &str| Decimal::from_str(s).unwrap();
        assert_eq!(check_rate(d("0.02"), true, false, "x").unwrap(), d("0.02"));
        assert!(check_rate(d("1"), true, false, "x").is_err());
        assert!(check_rate(d("0"), false, true, "x").is_err());
        assert_eq!(check_rate(d("1.0000"), false, true, "x").unwrap(), d("1"));
        assert!(check_rate(d("0.12345"), true, false, "x").is_err());
        assert!(check_rate(d("-0.1"), true, false, "x").is_err());
    }
}
