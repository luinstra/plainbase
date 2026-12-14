-- Each selected value uses a coercible storage class. The original SQL predicates remain untouched.
INSERT INTO id_map VALUES ('docs', 'coerced.md', 'abcdefghijklmnop', '2rest');
INSERT INTO id_map VALUES (x'646f6373', x'6d6972726f722e6d64', x'6162636465666768696a6b6c6d6e6f70', '2rest');
INSERT INTO retired_binding VALUES (x'6162636465666768696a6b6c6d6e6f70', x'646f6373', x'6f6c642e6d64', '4294967296rest', '99rest');
INSERT INTO retired_binding VALUES (x'6162636465666768696a6b6c6d6e6f70', 'docs', x'6f6c642e6d64', '4294967296rest', '99rest');
INSERT INTO identity_issue VALUES (x'50415443485f52454655534544', x'646f6373', x'636f65726365642e6d64', '', '', x'', 123);
INSERT INTO id_map VALUES ('docs', x'6d6972726f722e6d64', x'6162636465666768696a6b6c6d6e6f70', '2rest');
