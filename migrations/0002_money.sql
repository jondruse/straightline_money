-- Money is a whole number of the currency's smallest unit (cents for USD), next to its
-- currency code. STRICT tables refuse fractions. Money in is positive, money out is negative,
-- and a debt is a negative balance.
-- Days are text such as 2026-12-26, because banks send days, not moments.

CREATE TABLE accounts (
    id          INTEGER PRIMARY KEY,
    name        TEXT    NOT NULL,
    institution TEXT,
    kind        TEXT    NOT NULL CHECK (kind IN
        ('checking', 'savings', 'credit_card', 'loan', 'mortgage', 'property', 'other')),
    currency    TEXT    NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
    -- Which provider the account comes from, and its ID there. Both are empty for manual accounts.
    provider    TEXT,
    provider_id TEXT,
    -- Accounts that are switched off keep their data but count toward nothing.
    tracked     INTEGER NOT NULL DEFAULT 1 CHECK (tracked IN (0, 1)),
    created_at  INTEGER NOT NULL,
    CHECK ((provider IS NULL) = (provider_id IS NULL)),
    UNIQUE (provider, provider_id),
    -- Lets the tables below make sure that their currency is the account's.
    UNIQUE (id, currency)
) STRICT;

-- One balance a day, at most. The latest one is the current balance.
CREATE TABLE balances (
    account_id INTEGER NOT NULL,
    day        TEXT    NOT NULL CHECK (day IS date(day)),
    amount     INTEGER NOT NULL,
    currency   TEXT    NOT NULL,
    PRIMARY KEY (account_id, day),
    FOREIGN KEY (account_id, currency) REFERENCES accounts (id, currency) ON DELETE CASCADE
) STRICT, WITHOUT ROWID;

CREATE TABLE transactions (
    id          INTEGER PRIMARY KEY,
    account_id  INTEGER NOT NULL,
    -- The provider's newest ID for it. Earlier ones stay in imported_records.
    provider_id TEXT,
    day         TEXT    NOT NULL CHECK (day IS date(day)),
    amount      INTEGER NOT NULL,
    currency    TEXT    NOT NULL,
    description TEXT    NOT NULL,
    pending     INTEGER NOT NULL DEFAULT 0 CHECK (pending IN (0, 1)),
    created_at  INTEGER NOT NULL,
    UNIQUE (account_id, provider_id),
    FOREIGN KEY (account_id, currency) REFERENCES accounts (id, currency) ON DELETE CASCADE
) STRICT;

CREATE INDEX transactions_day ON transactions (day);
CREATE INDEX transactions_pending ON transactions (account_id, amount) WHERE pending = 1;

-- Every different version of what a provider sent, exactly as it came.
CREATE TABLE imported_records (
    id             INTEGER PRIMARY KEY,
    account_id     INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    provider_id    TEXT    NOT NULL,
    transaction_id INTEGER NOT NULL REFERENCES transactions (id) ON DELETE CASCADE,
    raw            TEXT    NOT NULL,
    received_at    INTEGER NOT NULL,
    UNIQUE (account_id, provider_id, raw)
) STRICT;

CREATE INDEX imported_records_transaction ON imported_records (transaction_id);
