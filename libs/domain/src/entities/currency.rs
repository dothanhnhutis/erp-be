//! Loại tiền dùng chung cho phiếu mua hàng, phiếu nhập kho, hoá đơn NCC.

use serde::{Deserialize, Serialize};

use crate::errors::DomainError;

/// Loại tiền của chứng từ (khớp CHECK `chk_*_currency`). Số tiền theo loại tiền này; quy đổi VND
/// theo `exchange_rate` của chứng từ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Currency {
    /// Tỉ giá luôn là 1.
    Vnd,
    Usd,
}

impl Currency {
    pub fn as_str(self) -> &'static str {
        match self {
            Currency::Vnd => "VND",
            Currency::Usd => "USD",
        }
    }
}

impl std::str::FromStr for Currency {
    type Err = DomainError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "VND" => Ok(Currency::Vnd),
            "USD" => Ok(Currency::Usd),
            other => Err(DomainError::InvalidCurrency(other.to_owned())),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use super::*;

    #[test]
    fn round_trips_through_db_strings_and_json() {
        for c in [Currency::Vnd, Currency::Usd] {
            assert_eq!(Currency::from_str(c.as_str()).unwrap(), c);
            assert_eq!(serde_json::to_value(c).unwrap(), c.as_str());
        }
        assert!(Currency::from_str("EUR").is_err());
    }
}
