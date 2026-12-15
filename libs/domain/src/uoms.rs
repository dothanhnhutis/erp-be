use rust_decimal::Decimal;

use crate::entities::item::UomDimension;

#[derive(Debug, Clone, Copy)]
pub struct StandardUom {
    pub code: &'static str,
    pub name: &'static str,
    pub dimension: UomDimension,
    pub ratio_to_anchor: Decimal,
}

const fn ratio(mantissa: u32, scale: u32) -> Decimal {
    Decimal::from_parts(mantissa, 0, 0, false, scale)
}

const fn uom(
    code: &'static str,
    name: &'static str,
    dimension: UomDimension,
    r: Decimal,
) -> StandardUom {
    StandardUom {
        code,
        name,
        dimension,
        ratio_to_anchor: r,
    }
}

use UomDimension::{Count, Length, Mass, Volume};

pub const STANDARD_UOMS: &[StandardUom] = &[
    uom("MG", "Miligam", Mass, ratio(1, 3)),
    uom("G", "Gam", Mass, ratio(1, 0)),
    uom("KG", "Kilôgam", Mass, ratio(1_000, 0)),
    uom("T", "Tấn", Mass, ratio(1_000_000, 0)),
    uom("ML", "Mililít", Volume, ratio(1, 0)),
    uom("L", "Lít", Volume, ratio(1_000, 0)),
    uom("MM", "Milimét", Length, ratio(1, 0)),
    uom("CM", "Xentimét", Length, ratio(10, 0)),
    uom("M", "Mét", Length, ratio(1_000, 0)),
    uom("PCS", "Cái", Count, ratio(1, 0)),
];

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use super::*;

    #[test]
    fn standard_uoms_fit_db_constraints() {
        let mut codes = HashSet::new();
        for u in STANDARD_UOMS {
            assert!(codes.insert(u.code), "trùng mã: {}", u.code);
            assert!(u.code.len() <= 20, "{}", u.code);
            assert!(
                u.code
                    .starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit())
                    && u.code
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || "._-".contains(c)),
                "{}",
                u.code
            );
            assert!(u.name.chars().count() <= 100, "{}", u.code);
            assert!(
                u.dimension.has_ratio(),
                "{}: PACK không có tỉ lệ chung",
                u.code
            );
            let r = u.ratio_to_anchor.normalize();
            assert!(r > Decimal::ZERO && r.scale() <= 6, "{}: {r}", u.code);
            assert!(
                r.trunc() < Decimal::from(1_000_000_000_000u64),
                "{}: {r}",
                u.code
            );
        }
    }

    #[test]
    fn each_dimension_has_exactly_one_anchor() {
        let mut anchors: HashMap<UomDimension, Vec<&str>> = HashMap::new();
        for u in STANDARD_UOMS {
            anchors.entry(u.dimension).or_default();
            if u.ratio_to_anchor == Decimal::ONE {
                anchors.get_mut(&u.dimension).unwrap().push(u.code);
            }
        }
        for (dimension, codes) in anchors {
            assert_eq!(codes.len(), 1, "{dimension:?}: {codes:?}");
        }
        let kg = STANDARD_UOMS.iter().find(|u| u.code == "KG").unwrap();
        assert_eq!(kg.ratio_to_anchor.to_string(), "1000");
        let mg = STANDARD_UOMS.iter().find(|u| u.code == "MG").unwrap();
        assert_eq!(mg.ratio_to_anchor.to_string(), "0.001");
    }
}
