-- What people want to save and to pay down on their cards, from the day that a pay period
-- starts. It goes on for later periods until there is a newer one.
CREATE TABLE plans (
    start_day TEXT    PRIMARY KEY,
    currency  TEXT    NOT NULL,
    -- Nothing means what regular transfers and goals come to.
    saving    INTEGER CHECK (saving >= 0),
    pay_down  INTEGER NOT NULL DEFAULT 0 CHECK (pay_down >= 0)
) STRICT;
