# Contributing

Issues and pull requests are welcome. For anything large, open an issue first.

## Run it

You need Rust and nothing else, and no Node. This runs the server on port 8080, with its files in `data` and `keys`:

```bash
cargo run
```

To fill a new copy with a made-up household, run this before or after creating a login. It refuses if there are accounts already:

```bash
cargo run -- demo
```

To try bank sync with a fake bank, run this and paste a token that it prints. Point `STRAIGHTLINE_DATA_DIR` and `STRAIGHTLINE_KEY_FILE` at a folder you can delete:

```bash
cargo run --example fake_bank
```

## Check it

CI runs these three, and all must pass:

```bash
cargo fmt --check
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo test
```

## Rules

- Every route goes through `src/web/mod.rs`. Anything that isn't a plain read needs a form token, and everything in the `private` router needs a login.
- Change the database by adding a file to `migrations`. Never edit one that has been released.
- Money is always `money::Money`: whole cents and a currency code, never a floating point number.
- Providers add transactions only through `import::import`, which removes duplicates and keeps the original records.
- A bank connection is a provider that returns `sync::Fetched`, like `src/simplefin.rs` does. `src/sync.rs` saves it and decides when to ask again. Never put an access link in an error or a log.
- Alerts are found in `src/alerts.rs` and sent by `src/send.rs`. Those and the providers are the only code that may contact another server.
- File formats live in `src/files`. A value that can't be read exactly is reported to the person, never guessed at or dropped in silence.
- Use only synthetic data in the repository and tests.
- Pages work without JavaScript, and nothing is loaded from another server. The content security policy blocks inline scripts and styles.

## Add a bank provider

1. Add a file next to `src/simplefin.rs` that signs in and turns the answer into `sync::Fetched`.
2. Give each transaction the provider's own ID. That is what keeps syncs free of duplicates.
3. Let `src/sync.rs` choose the provider by the name saved with the connection.
4. Test it against a fake server, as `tests/sync.rs` does with `tests/common/bank.rs`. Tests never contact a real bank.

Today `src/sync.rs` only knows SimpleFIN, so the first new provider also adds that choice.

## Report a security problem

Please don't open a public issue. Use "Report a vulnerability" on the repository's Security page.
