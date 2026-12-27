-- A HELOC, or another loan that people can borrow from again.
ALTER TABLE accounts ADD COLUMN is_credit_line INTEGER NOT NULL DEFAULT 0
    CHECK (is_credit_line IN (0, 1));
UPDATE accounts SET kind = 'loan', is_credit_line = 1
WHERE kind = 'mortgage' AND (lower(name) LIKE '%heloc%' OR lower(name) LIKE '%equity%'
    OR lower(name) LIKE '%line of credit%');

-- The property that a mortgage or a HELOC is for.
ALTER TABLE accounts ADD COLUMN property_id INTEGER REFERENCES accounts (id) ON DELETE SET NULL;

-- The loan that a recurring payment, or one payment, goes to. Nothing automatic changes what a
-- person decided, and a person can also decide that it's no loan.
ALTER TABLE recurring ADD COLUMN loan_id INTEGER REFERENCES accounts (id) ON DELETE SET NULL;
ALTER TABLE recurring ADD COLUMN loan_by TEXT CHECK (loan_by IN ('match', 'person'));
ALTER TABLE transactions ADD COLUMN loan_id INTEGER REFERENCES accounts (id) ON DELETE SET NULL;
ALTER TABLE transactions ADD COLUMN loan_by TEXT CHECK (loan_by IN ('match', 'person'));
CREATE INDEX transactions_loan ON transactions (loan_id) WHERE loan_id IS NOT NULL;

-- Accounts that people deleted, so that the next sync doesn't bring them back.
CREATE TABLE deleted_accounts (
    provider    TEXT    NOT NULL,
    provider_id TEXT    NOT NULL,
    bank_id     TEXT,
    name        TEXT    NOT NULL,
    deleted_at  INTEGER NOT NULL,
    PRIMARY KEY (provider, provider_id)
) STRICT, WITHOUT ROWID;
