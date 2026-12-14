DROP TABLE page_checkpoint;
CREATE VIEW page_checkpoint AS
SELECT X'00112233445566778899aabbccddeeff' AS id, 'main' AS root,
       CASE value WHEN 1 THEN 'valid' ELSE json_extract('broken', '$') END AS url_path
FROM (SELECT 1 AS value UNION ALL SELECT 2);
