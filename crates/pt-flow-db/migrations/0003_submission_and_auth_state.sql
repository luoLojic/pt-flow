ALTER TABLE admin ADD COLUMN auth_version INTEGER NOT NULL DEFAULT 1;

ALTER TABLE add_attempt ADD COLUMN state TEXT NOT NULL DEFAULT 'failed'
    CHECK (state IN ('failed', 'claimed', 'pending_confirmation'));
ALTER TABLE add_attempt ADD COLUMN lease_expires_at INTEGER;
