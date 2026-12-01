-- These values exercise SQLite affinity and coercion; TEXT affinity stores 42.5 as TEXT.
INSERT INTO api_tokens VALUES (
    'coerced', '01234567890123456789012345678901', X'63692D626F74',
    X'6167EDA080656E74', X'6964', X'524541445F4F4E4C59', ' -12tail', X'2D312E37', 9.75, NULL
);
INSERT INTO audit_log VALUES (
    'coerced', ' +12tail', X'68756D616E', X'6275696C74696E', 42.5,
    X'45444954', X'706167652D31', X'616C6C6F776564'
);
