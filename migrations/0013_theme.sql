-- How each person wants the app to look. "auto" follows the light or dark setting of the device.
ALTER TABLE users ADD COLUMN theme TEXT NOT NULL DEFAULT 'auto'
    CHECK (theme IN ('auto', 'light', 'dark'));
ALTER TABLE users ADD COLUMN light_accent TEXT NOT NULL DEFAULT 'violet'
    CHECK (light_accent IN ('gold', 'violet', 'magenta', 'teal', 'ink'));
ALTER TABLE users ADD COLUMN dark_accent TEXT NOT NULL DEFAULT 'ink'
    CHECK (dark_accent IN ('gold', 'violet', 'magenta', 'teal', 'ink'));
