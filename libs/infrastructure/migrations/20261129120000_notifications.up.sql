-- ==========================================================
-- THÔNG BÁO TRONG APP (+ email cho loại quan trọng)
--
-- - Nghiệp vụ (vd ghi sổ phiếu nhập) chèn job outbox `notification.create` mang SẴN id thông
--   báo (uuidv7) → worker dựng nội dung, chốt người nhận, INSERT `ON CONFLICT (id) DO NOTHING`:
--   job chạy lại không tạo trùng. Commit xong worker PUBLISH id lên Redis `erp:notifications`,
--   mỗi instance API đẩy xuống trình duyệt qua SSE.
-- - Người nhận chốt lúc tạo (user ACTIVE có quyền của loại, trừ người thao tác) → đổi quyền về
--   sau không đổi lịch sử.
-- - Loại mới: mỗi đợt thêm vào CHECK của `notifications` và `notification_preferences`.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    notifications (
        id UUID NOT NULL, -- app sinh (uuidv7) trong transaction nghiệp vụ, mang theo job
        type VARCHAR(50) NOT NULL,
        severity VARCHAR(10) NOT NULL, -- INFO | WARNING | CRITICAL
        title VARCHAR(200) NOT NULL,
        body VARCHAR(1000) NOT NULL,
        -- Chứng từ để erp-web mở đúng trang.
        entity_type VARCHAR(30),
        entity_id UUID,
        -- Chỉ mã để hiển thị (số phiếu, mã lô), không chứa dữ liệu nhạy cảm.
        data JSONB NOT NULL DEFAULT '{}'::JSONB,
        created_by UUID, -- NULL = hệ thống
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_notifications PRIMARY KEY (id),
        CONSTRAINT chk_notifications_type CHECK (type IN ('LOT_QC_PENDING', 'PO_CONFIRMED')),
        CONSTRAINT chk_notifications_severity CHECK (severity IN ('INFO', 'WARNING', 'CRITICAL')),
        CONSTRAINT chk_notifications_title CHECK (btrim(title) <> ''),
        CONSTRAINT chk_notifications_entity CHECK (
            (entity_type IS NULL) = (entity_id IS NULL)
            AND (
                entity_type IS NULL
                OR entity_type IN (
                    'LOT',
                    'GOODS_RECEIPT',
                    'STOCK_OPENING',
                    'PURCHASE_ORDER'
                )
            )
        ),
        CONSTRAINT chk_notifications_data CHECK (jsonb_typeof(data) = 'object')
    );

-- Tra thông báo của một chứng từ (vd thu hồi khi huỷ phiếu — làm sau).
CREATE INDEX IF NOT EXISTS idx_notifications_entity ON notifications (entity_type, entity_id)
WHERE
    entity_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    notification_recipients (
        notification_id UUID NOT NULL,
        user_id UUID NOT NULL,
        read_at TIMESTAMPTZ (3),
        emailed_at TIMESTAMPTZ (3), -- NULL = chưa gửi (hoặc người nhận tắt email)
        CONSTRAINT pk_notification_recipients PRIMARY KEY (notification_id, user_id)
    );

-- Hộp thư của user: mới nhất trước (uuidv7 tăng theo thời gian).
CREATE INDEX IF NOT EXISTS idx_notification_recipients_user ON notification_recipients (user_id, notification_id DESC);

-- Số chưa đọc + danh sách chưa đọc.
CREATE INDEX IF NOT EXISTS idx_notification_recipients_unread ON notification_recipients (user_id, notification_id DESC)
WHERE
    read_at IS NULL;

-- Bật / tắt email theo loại. Không có dòng = mặc định của loại (khai báo trong code).
-- Trong app luôn bật.
CREATE TABLE IF NOT EXISTS
    notification_preferences (
        user_id UUID NOT NULL,
        type VARCHAR(50) NOT NULL,
        email_enabled BOOLEAN NOT NULL,
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        updated_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_notification_preferences PRIMARY KEY (user_id, type),
        CONSTRAINT chk_notification_preferences_type CHECK (type IN ('LOT_QC_PENDING', 'PO_CONFIRMED'))
    );

ALTER TABLE notifications
ADD CONSTRAINT fk_notifications_created_by FOREIGN KEY (created_by) REFERENCES users (id) ON DELETE RESTRICT ON UPDATE CASCADE;

-- Dọn thông báo cũ (đợt sau) kéo theo người nhận.
ALTER TABLE notification_recipients
ADD CONSTRAINT fk_notification_recipients_notification_id FOREIGN KEY (notification_id) REFERENCES notifications (id) ON DELETE CASCADE ON UPDATE CASCADE;

ALTER TABLE notification_recipients
ADD CONSTRAINT fk_notification_recipients_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE ON UPDATE CASCADE;

ALTER TABLE notification_preferences
ADD CONSTRAINT fk_notification_preferences_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE ON UPDATE CASCADE;

-- Nhiều dòng, read_at đổi liên tục → không audit. Tuỳ chọn email vẫn audit.
INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'notifications',
        'thông báo trong app: nhiều dòng, sinh tự động từ chứng từ đã có audit'
    ),
    (
        'notification_recipients',
        'người nhận thông báo: read_at / emailed_at đổi liên tục'
    )
ON CONFLICT (table_name) DO NOTHING;

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
