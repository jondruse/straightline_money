-- Services that send bank data by themselves.
CREATE TABLE connections (
    id         INTEGER PRIMARY KEY,
    provider   TEXT    NOT NULL,
    -- What the provider gave us to sign in with. Encrypted with the key file, which is never in here.
    access     BLOB    NOT NULL,
    created_at INTEGER NOT NULL,
    -- When it last worked, and when to try next.
    synced_at  INTEGER,
    next_at    INTEGER NOT NULL,
    -- Tries in a row that got no answer.
    failures   INTEGER NOT NULL DEFAULT 0,
    problem    TEXT CHECK (problem IN ('locked', 'refused', 'unpaid', 'unreachable', 'unreadable'))
) STRICT;

-- Providers limit how often they can be asked, so every time is counted. Kept for a day.
CREATE TABLE connection_tries (
    connection_id INTEGER NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    tried_at      INTEGER NOT NULL
) STRICT;

CREATE INDEX connection_tries_connection ON connection_tries (connection_id);

-- The banks behind a connection. One can be here before it has any accounts.
CREATE TABLE banks (
    connection_id INTEGER NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    provider_id   TEXT    NOT NULL,
    name          TEXT    NOT NULL,
    PRIMARY KEY (connection_id, provider_id)
) STRICT;

ALTER TABLE accounts ADD COLUMN connection_id INTEGER REFERENCES connections (id) ON DELETE SET NULL;
-- The provider's ID for the bank it is at.
ALTER TABLE accounts ADD COLUMN bank_id TEXT;
-- When the provider last sent everything it has for this account.
ALTER TABLE accounts ADD COLUMN complete_at INTEGER;

CREATE INDEX accounts_connection ON accounts (connection_id);

-- What the provider said was wrong in the latest sync.
CREATE TABLE sync_notes (
    id            INTEGER PRIMARY KEY,
    connection_id INTEGER NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    bank_id       TEXT,
    account_id    INTEGER REFERENCES accounts (id) ON DELETE CASCADE,
    needs_sign_in INTEGER NOT NULL CHECK (needs_sign_in IN (0, 1)),
    message       TEXT    NOT NULL
) STRICT;

CREATE INDEX sync_notes_connection ON sync_notes (connection_id);
CREATE INDEX sync_notes_account ON sync_notes (account_id);

-- When a pending transaction disappeared at the bank. It counts toward nothing, but it stays,
-- because it can come back when it posts.
ALTER TABLE transactions ADD COLUMN gone_at INTEGER;
