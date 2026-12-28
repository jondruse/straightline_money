---
title: Change the code
summary: How to run and test Straightline, and the rules that all code must obey.
keywords: contribute, contributing, rust, cargo, tests, rules, clippy, build
---

You need Rust and no other tools. You do not need Node.

## Run the app

This command starts the server on port 8080. It puts its files in the folders `data` and `keys`.

```bash
cargo run
```

To add a demo household, run this command. It operates only if the database has no accounts.

```bash
cargo run -- demo
```

To try bank sync, use the fake bank. First set `STRAIGHTLINE_DATA_DIR` and `STRAIGHTLINE_KEY_FILE` to a folder that you can delete. Then run this command and use a token that it shows:

```bash
cargo run --example fake_bank
```

## Test a change

All of these commands must complete without errors. GitHub runs them for each pull request.

```bash
cargo fmt --check
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo test
```

## Rules for all code

- **Routes:** Put each route in `src/web/mod.rs`. A route that changes data must have a form token. A route in the `private` router must have a login.
- **Database:** To change the database, add a file to `migrations`. Do not edit a released migration.
- **Money:** Use `money::Money`, which holds whole cents and a currency code. Do not use floating point numbers.
- **Imports:** Add transactions only through `import::import`. It removes duplicates and keeps the original records.
- **Secrets:** Do not put an access link, a token or a password in an error or a log.
- **Network:** Only the providers and `src/send.rs` can connect to other servers.
- **Files:** If the code cannot read a value correctly, it must tell the person. It must not guess, and it must not ignore the value.
- **Data:** Use only made-up data in the repository and in the tests.
- **Pages:** Each page must operate without JavaScript. Do not load data from other servers. The security policy prevents inline scripts and inline styles.
- **Changes in place:** The server always makes a full page. `assets/app.js` compares it with the page on the screen, and changes only the parts that are different. Forms and links in `templates/app.html` get this function without more code. Do not write a different script for one page. Obey [Change pages in place](../decisions/0016-change-pages-in-place.md).
- **Lists:** If a person can add or remove rows, give each row an `id` or a `data-key` that does not change. Without it, the script can mix two rows.
- **Scripts:** The elements of a page can change at all times. Listen on `document`, or put the start of the function in `prepare` in `assets/app.js`.
- **Look:** Use the colors at the start of `assets/app.css`, which have a light and a dark value. Do not put a color directly in a rule. The accent color is only for the logo, the main number, links, focus and charts. It does not change the colors of bills, of cards and loans, or of savings. Examine a changed page in light and in dark, on a wide and on a narrow screen.
- **Icons:** If you change an icon, increase the number after `?v=` in `templates/base.html` and `assets/app.webmanifest`. Browsers keep old icons for a long time.

## Where the code is

| Path | Contents |
| --- | --- |
| `src/` | The rules for money, imports, alerts and all other functions |
| `src/web/` | The pages and the forms |
| `src/files/` | The file formats |
| `src/simplefin.rs`, `src/sync.rs` | Bank sync |
| `src/docs.rs` | The docs and the search |
| `templates/` | The HTML |
| `assets/` | Styles, scripts, fonts and images |
| `migrations/` | The changes to the database |
| `tests/` | The tests of the full app |
| `docs/` | This documentation |

## Complete the change

A change is complete only when its docs are correct. Refer to [Write documentation](write-documentation.md).
