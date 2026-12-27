# Straightline

An open source, self-hosted money tracker for a household. One small binary, one SQLite file, US banks first.

- **Two piles of money**: what's allocated until your next payday, and what's left to spend.
- **Recurring payments**, such as rent, bills and subscriptions, found by themselves, with price increases, renewals and overlaps.
- **Savings goals** that are set aside first.
- **A bill calendar** and a forecast of what your accounts will hold.
- **Net worth and spending** over time, by month and category.
- **Alerts** by email, ntfy or webhook.
- **Bank sync** through [SimpleFIN](https://bridge.simplefin.org), or CSV and OFX files from any bank.
- **A login for each person**, and everyone sees everything.

This is an early build, without a release yet.

## Run it

You need Docker with Compose. In a copy of this repository:

```bash
docker compose up -d --build
```

Read the setup code from the log, open `http://YOUR-SERVER:8080` and create the first login:

```bash
docker compose logs straightline
```

## Read more

- [Install and update](docs/install.md): time zone, HTTPS, phones and settings
- [Back up and restore](docs/backup.md)
- [Using Straightline](docs/using.md)
- [Contributing](CONTRIBUTING.md)

## Privacy

There is no telemetry. Straightline only contacts SimpleFIN, if you connect a bank, and the places you choose for alerts. The links and passwords for those are encrypted with a key that is kept apart from the database.

## Third-party files

`assets/htmx.min.js` is [htmx](https://htmx.org) (0BSD). The fonts are [Geist and Geist Mono](https://github.com/vercel/geist-font) (OFL 1.1, in `assets/fonts/OFL.txt`). The icons in `src/ui.rs` are from [Lucide](https://lucide.dev) (ISC).
