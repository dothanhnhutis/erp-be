-- ==========================================================
-- ẢNH + TÀI LIỆU CỦA HÀNG HOÁ
--
-- - Object nằm trên storage, metadata chung ở `files` (người upload, kích thước, MIME...).
-- - Ảnh: bucket PUBLIC, key `items/{item_id}/images/{file_id}/main.jpg` + `thumb.jpg`. App xử lý
--   lại ảnh (bỏ EXIF, encode JPEG) trước khi lưu. Tối đa 1 ảnh chính mỗi hàng hoá.
-- - Tài liệu (MSDS, TDS, thành phần...): bucket PRIVATE, chỉ tải qua URL ký tạm thời. Key
--   `items/{item_id}/documents/{file_id}.{pdf|doc|docx}`.
-- - Giữ lịch sử: upload bản mới không xoá bản cũ. Bản hiện hành tính khi đọc (bản mới nhất
--   của mỗi (doc_type, vendor_id); CERTIFICATE / OTHER thì bản nào cũng hiện hành).
-- - Xoá: app xoá dòng, xoá mềm `files` và xếp job outbox xoá object trong cùng transaction.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    item_images (
        file_id UUID NOT NULL,
        item_id UUID NOT NULL,
        width INTEGER NOT NULL, -- kích thước ảnh chính (px)
        height INTEGER NOT NULL,
        is_primary BOOLEAN NOT NULL DEFAULT FALSE, -- ảnh hiện ở danh sách hàng hoá
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_item_images PRIMARY KEY (file_id),
        CONSTRAINT chk_item_images_size CHECK (
            width > 0
            AND height > 0
        )
    );

CREATE TABLE IF NOT EXISTS
    item_documents (
        file_id UUID NOT NULL,
        item_id UUID NOT NULL,
        doc_type VARCHAR(20) NOT NULL,
        vendor_id UUID, -- NCC / nhà sản xuất cấp tài liệu; NULL = tài liệu nội bộ
        title VARCHAR(255) NOT NULL,
        version VARCHAR(50), -- số phiên bản ghi trên tài liệu (vd "Rev. 3")
        issued_on DATE, -- ngày ban hành / sửa đổi
        expires_on DATE, -- hết hạn / cần xem xét lại (chứng nhận, MSDS)
        notes VARCHAR(1000),
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_item_documents PRIMARY KEY (file_id),
        CONSTRAINT chk_item_documents_doc_type CHECK (
            doc_type IN (
                'MSDS',
                'TDS',
                'COMPOSITION',
                'SPECIFICATION',
                'CERTIFICATE',
                'OTHER'
            )
        ),
        CONSTRAINT chk_item_documents_title CHECK (btrim(title) <> ''),
        CONSTRAINT chk_item_documents_expires_on CHECK (
            expires_on IS NULL
            OR issued_on IS NULL
            OR expires_on >= issued_on
        )
    );

CREATE UNIQUE INDEX IF NOT EXISTS uq_item_images_one_primary ON item_images (item_id)
WHERE
    is_primary;

CREATE INDEX IF NOT EXISTS idx_item_images_item_id ON item_images (item_id);

CREATE INDEX IF NOT EXISTS idx_item_documents_item_id_doc_type ON item_documents (item_id, doc_type);

CREATE INDEX IF NOT EXISTS idx_item_documents_vendor_id ON item_documents (vendor_id);

-- ==========================================================
-- Khoá ngoại
-- ==========================================================
ALTER TABLE item_images
ADD CONSTRAINT fk_item_images_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_images
ADD CONSTRAINT fk_item_images_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_documents
ADD CONSTRAINT fk_item_documents_file_id FOREIGN KEY (file_id) REFERENCES files (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_documents
ADD CONSTRAINT fk_item_documents_item_id FOREIGN KEY (item_id) REFERENCES items (id) ON DELETE RESTRICT ON UPDATE CASCADE;

ALTER TABLE item_documents
ADD CONSTRAINT fk_item_documents_vendor_id FOREIGN KEY (vendor_id) REFERENCES vendors (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
