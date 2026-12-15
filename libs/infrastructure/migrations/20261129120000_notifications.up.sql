CREATE TABLE IF NOT EXISTS
    notifications (
        id UUID NOT NULL,
        type VARCHAR(50) NOT NULL,
        severity VARCHAR(10) NOT NULL,
        title VARCHAR(200) NOT NULL,
        body VARCHAR(1000) NOT NULL,
        entity_type VARCHAR(30),
        entity_id UUID,
        data JSONB NOT NULL DEFAULT '{}'::JSONB,
        created_by UUID,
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

CREATE INDEX IF NOT EXISTS idx_notifications_entity ON notifications (entity_type, entity_id)
WHERE
    entity_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS
    notification_recipients (
        notification_id UUID NOT NULL,
        user_id UUID NOT NULL,
        read_at TIMESTAMPTZ (3),
        emailed_at TIMESTAMPTZ (3),
        CONSTRAINT pk_notification_recipients PRIMARY KEY (notification_id, user_id)
    );

CREATE INDEX IF NOT EXISTS idx_notification_recipients_user ON notification_recipients (user_id, notification_id DESC);

CREATE INDEX IF NOT EXISTS idx_notification_recipients_unread ON notification_recipients (user_id, notification_id DESC)
WHERE
    read_at IS NULL;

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

ALTER TABLE notification_recipients
ADD CONSTRAINT fk_notification_recipients_notification_id FOREIGN KEY (notification_id) REFERENCES notifications (id) ON DELETE CASCADE ON UPDATE CASCADE;

ALTER TABLE notification_recipients
ADD CONSTRAINT fk_notification_recipients_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE ON UPDATE CASCADE;

ALTER TABLE notification_preferences
ADD CONSTRAINT fk_notification_preferences_user_id FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE ON UPDATE CASCADE;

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

SELECT sync_updated_at_triggers ();

SELECT sync_audit_triggers ();
