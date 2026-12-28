CREATE TABLE extension_cache_new (
    package_name TEXT NOT NULL,
    key TEXT NOT NULL,
    data BLOB NOT NULL,
    size INTEGER NOT NULL,
    expiry_timestamp INTEGER,
    PRIMARY KEY (package_name, key)
) STRICT;

INSERT INTO extension_cache_new (package_name, key, data, size, expiry_timestamp)
SELECT package_name, key, data, size, expiry_timestamp FROM extension_cache;

DROP TABLE extension_cache;
ALTER TABLE extension_cache_new RENAME TO extension_cache;
CREATE INDEX idx_cache_expiry ON extension_cache(expiry_timestamp);
