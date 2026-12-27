-- Which part of the budget a category's spending belongs to. Bills and subscriptions that
-- Straightline knows are always fixed, whatever their category.
ALTER TABLE categories ADD COLUMN budget TEXT NOT NULL DEFAULT 'flexible'
    CHECK (budget IN ('fixed', 'occasional', 'flexible'));
UPDATE categories SET budget = 'fixed'
    WHERE look IN ('housing', 'utilities', 'insurance', 'kids', 'subscriptions');
UPDATE categories SET budget = 'occasional' WHERE look IN ('travel', 'gifts');

-- The one number for flexible spending. It holds from its month on, until a later one.
CREATE TABLE budget_flexible (
    month    TEXT    PRIMARY KEY CHECK (month IS date(month) AND month LIKE '%-01'),
    amount   INTEGER NOT NULL CHECK (amount >= 0),
    currency TEXT    NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]')
) STRICT;

-- What to set aside each month for a category with occasional costs, in the same way.
-- What isn't spent carries over.
CREATE TABLE budget_occasional (
    category_id INTEGER NOT NULL REFERENCES categories (id) ON DELETE CASCADE,
    month       TEXT    NOT NULL CHECK (month IS date(month) AND month LIKE '%-01'),
    amount      INTEGER NOT NULL CHECK (amount >= 0),
    currency    TEXT    NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
    PRIMARY KEY (category_id, month)
) STRICT, WITHOUT ROWID;

CREATE TABLE goals (
    id         INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL CHECK (name <> ''),
    target     INTEGER NOT NULL CHECK (target > 0),
    currency   TEXT    NOT NULL CHECK (currency GLOB '[A-Z][A-Z][A-Z]'),
    by_day     TEXT    CHECK (by_day IS date(by_day)),
    -- The account that holds the money. Its whole balance counts, so it can only have one goal.
    -- Without one, people enter what they save.
    account_id INTEGER UNIQUE REFERENCES accounts (id) ON DELETE SET NULL,
    created_at INTEGER NOT NULL
) STRICT;

-- Money that people put toward a goal by hand, or took out of it.
CREATE TABLE goal_entries (
    id         INTEGER PRIMARY KEY,
    goal_id    INTEGER NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
    day        TEXT    NOT NULL CHECK (day IS date(day)),
    amount     INTEGER NOT NULL CHECK (amount <> 0),
    created_at INTEGER NOT NULL
) STRICT;

CREATE INDEX goal_entries_goal ON goal_entries (goal_id);
