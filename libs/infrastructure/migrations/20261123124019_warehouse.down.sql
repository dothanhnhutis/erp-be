-- Xoá chung một lệnh: Postgres tự xử lý khoá ngoại giữa 3 bảng.
-- Trigger updated_at / audit bị xoá cùng bảng.
DROP TABLE IF EXISTS storage_bins,
warehouse_zones,
locations;
