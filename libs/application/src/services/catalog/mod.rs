pub mod item;
pub mod item_file;
pub mod uom;

use rust_decimal::Decimal;

use crate::{
    errors::AppError,
    services::master_data::{DecimalLimit, check_decimal},
};

pub const UOM_CODE_MAX_CHARS: usize = 20;
pub const UOM_NAME_MAX_CHARS: usize = 100;
pub const ITEM_CODE_MAX_CHARS: usize = 40;
pub const ITEM_NAME_MAX_CHARS: usize = 255;

const RATIO_LIMIT: DecimalLimit = DecimalLimit {
    max_scale: 6,
    int_digits: 12,
    allow_zero: false,
};

pub(crate) fn check_positive_decimal(value: Decimal, message: &str) -> Result<Decimal, AppError> {
    check_decimal(value, RATIO_LIMIT, message)
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn decimals_must_be_positive_and_fit_numeric_18_6() {
        let d = |s: &str| Decimal::from_str(s).unwrap();
        for ok in [
            "0.000001",
            "24",
            "0.79",
            "999999999999.999999",
            "1000.000000",
        ] {
            assert!(check_positive_decimal(d(ok), "x").is_ok(), "{ok}");
        }
        assert_eq!(
            check_positive_decimal(d("1000.000000"), "x")
                .unwrap()
                .to_string(),
            "1000"
        );
        for bad in ["0", "-1", "0.0000001", "1000000000000", "1.1234567"] {
            assert!(
                matches!(check_positive_decimal(d(bad), "sai"), Err(AppError::Validation(m)) if m == "sai"),
                "{bad}"
            );
        }
    }
}
