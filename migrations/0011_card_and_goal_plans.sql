-- What people plan for each card, and what its statement says, from the day that a pay period
-- starts. It goes on for later periods until there is a newer one.
CREATE TABLE card_plans (
    account_id INTEGER NOT NULL REFERENCES accounts (id) ON DELETE CASCADE,
    start_day  TEXT    NOT NULL,
    -- What to pay on top of the minimum and new spending.
    extra      INTEGER NOT NULL DEFAULT 0 CHECK (extra >= 0),
    minimum    INTEGER CHECK (minimum >= 0),
    due_day    INTEGER CHECK (due_day BETWEEN 1 AND 31),
    -- In hundredths of a percent a year, so 2499 is 24.99%.
    rate       INTEGER CHECK (rate BETWEEN 0 AND 9999),
    PRIMARY KEY (account_id, start_day)
) STRICT;

-- What people plan to save for each goal, in the same way.
CREATE TABLE goal_plans (
    goal_id   INTEGER NOT NULL REFERENCES goals (id) ON DELETE CASCADE,
    start_day TEXT    NOT NULL,
    -- Nothing means what it takes to reach the goal in time.
    amount    INTEGER CHECK (amount >= 0),
    PRIMARY KEY (goal_id, start_day)
) STRICT;

-- There was one amount for all cards. It goes to the first card.
INSERT INTO card_plans (account_id, start_day, extra)
SELECT card.id, plans.start_day, plans.pay_down
FROM plans JOIN (
    SELECT currency, MIN(id) AS id FROM accounts
    WHERE kind = 'credit_card' AND tracked = 1 GROUP BY currency
) card ON card.currency = plans.currency;

ALTER TABLE plans DROP COLUMN pay_down;
