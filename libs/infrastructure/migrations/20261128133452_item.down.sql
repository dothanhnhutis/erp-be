-- Trigger trg_uoms_protect_system và trigger audit / updated_at mất theo bảng.
DROP TABLE IF EXISTS item_uom_conversions, items, uoms;

DROP FUNCTION IF EXISTS protect_system_uoms ();
