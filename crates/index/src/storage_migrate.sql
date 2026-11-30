-- Executed only inside the owner's IMMEDIATE transaction after schema-4 admission.
-- Strict conversion rejects mixed, malformed or unknown values; it never guesses.
-- IDs, raw path, identity, full JSON, all other fields and FTS rowids are unchanged.
UPDATE entry SET parent=fm_scope_pack(parent),scopepath=fm_scope_pack(scopepath);
UPDATE metadata SET value=5 WHERE key='schema' AND value=4;
