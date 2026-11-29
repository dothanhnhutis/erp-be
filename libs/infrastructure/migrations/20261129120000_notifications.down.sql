DROP TABLE IF EXISTS notification_preferences,
notification_recipients,
notifications;

DELETE FROM audit_excluded_tables
WHERE
    table_name IN ('notifications', 'notification_recipients');
