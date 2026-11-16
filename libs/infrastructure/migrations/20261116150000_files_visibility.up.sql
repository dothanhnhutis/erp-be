-- Phân loại file theo cách truy cập:
--   PUBLIC  : bucket public, ai có URL cũng đọc được (avatar). Key khó đoán, không ghi đè.
--   PRIVATE : bucket riêng, chỉ đọc qua URL ký tạm thời (hồ sơ, ảnh chứng từ — làm sau).
-- Mặc định PRIVATE: quên ghi rõ thì file không bị lộ.
ALTER TABLE files
ADD COLUMN IF NOT EXISTS visibility VARCHAR(10) NOT NULL DEFAULT 'PRIVATE';

ALTER TABLE files
ADD CONSTRAINT chk_files_visibility CHECK (visibility IN ('PUBLIC', 'PRIVATE'));
