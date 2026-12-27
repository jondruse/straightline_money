-- One accent color for light and dark. A person keeps the color for the mode that they use.
-- If the app follows the device, that is the color for light, unless only the one for dark was changed.
ALTER TABLE users ADD COLUMN accent TEXT NOT NULL DEFAULT 'violet'
    CHECK (accent IN ('gold', 'violet', 'magenta', 'teal', 'ink'));
UPDATE users SET accent = CASE
    WHEN theme = 'dark' THEN dark_accent
    WHEN theme = 'auto' AND light_accent = 'violet' AND dark_accent <> 'ink' THEN dark_accent
    ELSE light_accent
END;
ALTER TABLE users DROP COLUMN light_accent;
ALTER TABLE users DROP COLUMN dark_accent;
