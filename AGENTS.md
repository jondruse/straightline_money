# Instructions for coding agents

Straightline is an open source money tracker for a household. It is one Rust program with one SQLite file. The folder `docs` is the source of truth for what it does, and why.

## Before you change something

1. Read [docs/README.md](docs/README.md) for the overview and the terms.
2. Read the page in [docs/features/](docs/features/) for the part that you will change.
3. Read [Change the code](docs/development/change-the-code.md) for the rules that all code must obey.
4. Search [docs/decisions/](docs/decisions/) for your topic, and obey the accepted decisions.

If the docs and the code disagree, tell the person who gave you the task. Find out which one is correct, then correct the other one in the same change.

## When you change something

The docs are part of the change. Do these steps in the same commit as the code:

1. Update each page in `docs/` that is not correct after your change. Search for the words that you changed.
2. If a person who uses the app can see the change, add an entry in `docs/changelog/`.
3. If you made an important choice, add a record in `docs/decisions/` with the status `proposed`. Only the owner of the project can make it `accepted`.
4. Obey the rules in [Write documentation](docs/development/write-documentation.md). They include the templates and the language, which is Simplified Technical English.

If a reason is not known, ask the person. Do not make up a reason.

## Before you tell a person that you are done

Run these commands. All of them must complete without errors.

```bash
cargo fmt --check
```

```bash
cargo clippy --all-targets -- -D warnings
```

```bash
cargo test
```

Then read the docs that you changed one more time. The tests cannot find a sentence that is incorrect.

In your report, name the docs that you changed. If you changed none, give the reason.

## Always

- Use only made-up data in the code, the tests and the docs. This repository is public.
- Do not put secrets, or the names and data of real people, in a file or a log.
- If a person corrects you about something that the docs did not say, add it to the docs.
