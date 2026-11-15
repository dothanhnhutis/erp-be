-- ==========================================================
-- outbox_events: Transactional Outbox.
-- Use case ghi sự kiện vào bảng này CÙNG transaction với dữ liệu nghiệp vụ;
-- erp-worker (relay) đọc và publish lên RabbitMQ → không mất job khi RabbitMQ/worker tạm sập.
--
-- QUY ƯỚC: payload KHÔNG chứa secret (token, mật khẩu) — chỉ id để worker tự tra cứu.
-- ==========================================================
CREATE TABLE IF NOT EXISTS
    outbox_events (
        id UUID NOT NULL DEFAULT uuidv7 (),
        topic VARCHAR(100) NOT NULL, -- routing key RabbitMQ, vd 'email.activation'
        payload JSONB NOT NULL,
        attempts INTEGER NOT NULL DEFAULT 0, -- số lần publish thất bại
        last_error TEXT,
        available_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(), -- chưa tới giờ thì relay bỏ qua (backoff)
        published_at TIMESTAMPTZ (3), -- NULL = chưa publish
        created_at TIMESTAMPTZ (3) NOT NULL DEFAULT NOW(),
        CONSTRAINT pk_outbox_events PRIMARY KEY (id)
    );

-- relay: lấy các event chưa publish đã tới hạn
CREATE INDEX IF NOT EXISTS idx_outbox_events_pending ON outbox_events (available_at)
WHERE
    published_at IS NULL;

-- dọn event đã publish lâu ngày
CREATE INDEX IF NOT EXISTS idx_outbox_events_published ON outbox_events (published_at)
WHERE
    published_at IS NOT NULL;

-- ==========================================================
-- Báo relay ngay khi có event mới (NOTIFY chỉ được gửi khi transaction COMMIT).
-- Relay vẫn poll định kỳ phòng khi lỡ notification.
-- ==========================================================
CREATE
OR REPLACE FUNCTION notify_outbox_event () RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify('outbox_events', NEW.id::TEXT);
    RETURN NULL;
END;
$$;

DROP TRIGGER IF EXISTS trg_outbox_events_notify ON outbox_events;

CREATE TRIGGER trg_outbox_events_notify
AFTER INSERT ON outbox_events FOR EACH ROW
EXECUTE FUNCTION notify_outbox_event ();

-- Hàng đợi kỹ thuật, ghi/xoá liên tục → không audit.
INSERT INTO
    audit_excluded_tables (table_name, reason)
VALUES
    (
        'outbox_events',
        'hàng đợi kỹ thuật (transactional outbox), ghi/xoá liên tục'
    )
ON CONFLICT (table_name) DO NOTHING;

-- ==========================================================
-- Gắn trigger cho các bảng hiện có (luôn đặt cuối file)
-- ==========================================================
SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
