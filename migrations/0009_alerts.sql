-- What people want to hear about. There is always exactly one row.
CREATE TABLE alert_settings (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    over_budget INTEGER NOT NULL DEFAULT 1 CHECK (over_budget IN (0, 1)),
    large       INTEGER NOT NULL DEFAULT 1 CHECK (large IN (0, 1)),
    -- In the smallest unit of the main currency.
    large_from  INTEGER NOT NULL DEFAULT 50000 CHECK (large_from > 0),
    bills       INTEGER NOT NULL DEFAULT 1 CHECK (bills IN (0, 1)),
    bills_days  INTEGER NOT NULL DEFAULT 3 CHECK (bills_days BETWEEN 0 AND 30),
    changes     INTEGER NOT NULL DEFAULT 1 CHECK (changes IN (0, 1))
) STRICT;

INSERT INTO alert_settings (id) VALUES (1);

-- Each thing worth telling is here once, whether or not it was sent anywhere.
CREATE TABLE alerts (
    id         INTEGER PRIMARY KEY,
    -- What it is about, so that nothing is told twice.
    key        TEXT    NOT NULL UNIQUE,
    kind       TEXT    NOT NULL CHECK (kind IN ('over_budget', 'large', 'bill', 'change')),
    title      TEXT    NOT NULL,
    body       TEXT    NOT NULL,
    -- The page about it.
    path       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX alerts_created ON alerts (created_at);

CREATE TABLE alert_destinations (
    id         INTEGER PRIMARY KEY,
    kind       TEXT    NOT NULL CHECK (kind IN ('email', 'ntfy', 'webhook')),
    -- For people, without anything secret.
    label      TEXT    NOT NULL,
    -- Its address and sign-in. Encrypted with the key file, which is never in here.
    details    BLOB    NOT NULL,
    created_at INTEGER NOT NULL,
    -- When it last worked, and when to try next.
    sent_at    INTEGER,
    next_at    INTEGER NOT NULL DEFAULT 0,
    -- Tries in a row that failed.
    failures   INTEGER NOT NULL DEFAULT 0,
    problem    TEXT CHECK (problem IN ('locked', 'refused', 'insecure', 'rejected', 'unreachable'))
) STRICT;

-- What still has to go out.
CREATE TABLE alert_sends (
    destination_id INTEGER NOT NULL REFERENCES alert_destinations (id) ON DELETE CASCADE,
    alert_id       INTEGER NOT NULL REFERENCES alerts (id) ON DELETE CASCADE,
    PRIMARY KEY (destination_id, alert_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX alert_sends_alert ON alert_sends (alert_id);
