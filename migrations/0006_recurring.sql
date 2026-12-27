-- Subscriptions and bills. Most are found in the transactions, and people can add their own.
CREATE TABLE recurring (
    id           INTEGER PRIMARY KEY,
    name         TEXT    NOT NULL CHECK (name <> ''),
    kind         TEXT    NOT NULL CHECK (kind IN ('subscription', 'bill')),
    state        TEXT    NOT NULL CHECK (state IN ('active', 'unsure', 'dismissed', 'cancelled')),
    -- Once a person has decided something about it, nothing automatic changes or removes it.
    decided      INTEGER NOT NULL DEFAULT 0 CHECK (decided IN (0, 1)),
    by_hand      INTEGER NOT NULL DEFAULT 0 CHECK (by_hand IN (0, 1)),
    every        TEXT    NOT NULL CHECK (every IN ('week', 'two_weeks', 'month', 'quarter', 'year')),
    currency     TEXT    NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
    -- What a person expects, for as long as there are no charges to go by. Costs are positive.
    amount       INTEGER CHECK (amount > 0),
    next_day     TEXT    CHECK (next_day IS date(next_day)),
    account_id   INTEGER REFERENCES accounts (id) ON DELETE SET NULL,
    -- What kind of service it is, if the guess from the name is wrong.
    service      TEXT,
    owner_id     INTEGER REFERENCES users (id) ON DELETE SET NULL,
    category_id  INTEGER REFERENCES categories (id) ON DELETE SET NULL,
    trial_ends   TEXT    CHECK (trial_ends IS date(trial_ends)),
    cancelled_on TEXT    CHECK (cancelled_on IS date(cancelled_on)),
    cancel_url   TEXT,
    notes        TEXT,
    created_at   INTEGER NOT NULL
) STRICT;

-- Which charges belong to it.
CREATE TABLE recurring_payees (
    id           INTEGER PRIMARY KEY,
    recurring_id INTEGER NOT NULL REFERENCES recurring (id) ON DELETE CASCADE,
    -- In lowercase. It's the whole payee without its numbers, or any part if a person typed it.
    text         TEXT    NOT NULL CHECK (text <> ''),
    is_part      INTEGER NOT NULL DEFAULT 0 CHECK (is_part IN (0, 1)),
    -- Set when one payee charges for several things, which only these tell apart.
    account_id   INTEGER REFERENCES accounts (id) ON DELETE CASCADE,
    amount       INTEGER
) STRICT;

CREATE INDEX recurring_payees_recurring ON recurring_payees (recurring_id);

-- What people have dealt with, so that it isn't shown again.
CREATE TABLE recurring_seen (
    recurring_id INTEGER NOT NULL REFERENCES recurring (id) ON DELETE CASCADE,
    flag         TEXT    NOT NULL,
    day          TEXT    NOT NULL,
    PRIMARY KEY (recurring_id, flag, day)
) STRICT, WITHOUT ROWID;

ALTER TABLE transactions ADD COLUMN recurring_id INTEGER REFERENCES recurring (id) ON DELETE SET NULL;
CREATE INDEX transactions_recurring ON transactions (recurring_id) WHERE recurring_id IS NOT NULL;
