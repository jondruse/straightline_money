CREATE TABLE categories (
    id         INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL UNIQUE COLLATE NOCASE CHECK (name <> ''),
    kind       TEXT    NOT NULL CHECK (kind IN ('spending', 'income')),
    -- Its icon and color. This stays the same when someone renames the category.
    look       TEXT    NOT NULL,
    created_at INTEGER NOT NULL
) STRICT;

INSERT INTO categories (name, kind, look, created_at) VALUES
    ('Groceries', 'spending', 'groceries', unixepoch()),
    ('Dining', 'spending', 'dining', unixepoch()),
    ('Housing', 'spending', 'housing', unixepoch()),
    ('Utilities', 'spending', 'utilities', unixepoch()),
    ('Gas', 'spending', 'gas', unixepoch()),
    ('Transportation', 'spending', 'transportation', unixepoch()),
    ('Shopping', 'spending', 'shopping', unixepoch()),
    ('Subscriptions', 'spending', 'subscriptions', unixepoch()),
    ('Entertainment', 'spending', 'entertainment', unixepoch()),
    ('Health', 'spending', 'health', unixepoch()),
    ('Insurance', 'spending', 'insurance', unixepoch()),
    ('Kids', 'spending', 'kids', unixepoch()),
    ('Travel', 'spending', 'travel', unixepoch()),
    ('Gifts', 'spending', 'gifts', unixepoch()),
    ('Income', 'income', 'income', unixepoch());

-- "If the payee contains this text, use this category."
CREATE TABLE rules (
    id          INTEGER PRIMARY KEY,
    text        TEXT    NOT NULL UNIQUE COLLATE NOCASE CHECK (text <> ''),
    category_id INTEGER NOT NULL REFERENCES categories (id) ON DELETE CASCADE,
    created_at  INTEGER NOT NULL
) STRICT;

ALTER TABLE transactions ADD COLUMN category_id INTEGER REFERENCES categories (id) ON DELETE SET NULL;
-- Who chose it. What a person chose is never changed by anything else, including the choice
-- to have no category.
ALTER TABLE transactions ADD COLUMN category_by TEXT CHECK (category_by IN ('person', 'rule', 'file'));
-- What the bank's file said, for when no person or rule says otherwise.
ALTER TABLE transactions ADD COLUMN file_category_id INTEGER REFERENCES categories (id) ON DELETE SET NULL;

-- Moves between the household's own accounts, which are neither spending nor income.
ALTER TABLE transactions ADD COLUMN is_transfer INTEGER NOT NULL DEFAULT 0 CHECK (is_transfer IN (0, 1));
-- The other half, if it's known.
ALTER TABLE transactions ADD COLUMN transfer_with INTEGER REFERENCES transactions (id) ON DELETE SET NULL;
ALTER TABLE transactions ADD COLUMN transfer_by TEXT CHECK (transfer_by IN ('person', 'match'));

CREATE INDEX transactions_amount ON transactions (amount);
CREATE INDEX transactions_category ON transactions (category_id);
CREATE INDEX transactions_file_category ON transactions (file_category_id);
CREATE INDEX transactions_transfer ON transactions (transfer_with);
CREATE INDEX rules_category ON rules (category_id);
