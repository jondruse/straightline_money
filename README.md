# Straightline

Straightline is an open source money tracker for a household. You run it on your own server. It is one small program with one SQLite file, and it supports US banks first.

- **A plan until your next payday:** your bills, what to pay on cards, what to save, and what is safe to spend.
- **Recurring payments:** Straightline finds rent, bills and subscriptions. It tells you about price increases and renewals.
- **Savings goals:** Straightline sets this money aside first.
- **Calendar and forecast:** when bills are due, and what your accounts will probably hold.
- **Income and net worth:** for each pay period and month.
- **Cards and loans:** the balance, the interest rate and an estimate of when each one is paid.
- **Alerts:** by email, ntfy or webhook.
- **Bank sync:** through [SimpleFIN](https://bridge.simplefin.org), or CSV and OFX files from any bank.
- **A login for each person:** all people in the household see everything.

This is an early version. There is no release yet.

## Run it

You need Docker with Compose. Run this command in a copy of this repository:

```bash
docker compose up -d --build
```

Read the setup code in the log:

```bash
docker compose logs straightline
```

Then open `http://YOUR-SERVER:8080`, enter the code and make the first login.

## Read more

The [documentation](docs/README.md) is in this repository. You can also read and search it in the app, under **Docs**.

- [Install and update](docs/guides/install-and-update.md): time zone, HTTPS, phones and settings
- [Back up and restore](docs/guides/back-up-and-restore.md)
- [How each part operates](docs/features/)
- [What changed](docs/changelog/)
- [Contributing](CONTRIBUTING.md)

## Privacy

Straightline sends no usage data. It connects only to SimpleFIN, if you connect a bank, and to the places that you select for alerts. It encrypts the links and passwords for those services. The key is not in the database.

## Third-party files

- `assets/htmx.min.js` is [htmx](https://htmx.org) (0BSD).
- The fonts are [Hanken Grotesk](https://github.com/marcologous/hanken-grotesk) (OFL 1.1, in `assets/fonts/OFL-Hanken-Grotesk.txt`) and [Geist Mono](https://github.com/vercel/geist-font) (OFL 1.1, in `assets/fonts/OFL-Geist.txt`).
- The icons in `src/ui.rs` are from [Lucide](https://lucide.dev) (ISC).
