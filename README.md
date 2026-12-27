# Straightline

An open source, self-hosted money tracker. One small binary, one SQLite file, and no telemetry.

This is an early build. So far it has household logins, bank sync, file import, transactions, categories, subscriptions, bills, a forecast, budgets, goals, reports on net worth and spending, and alerts.

## Run it

```bash
docker compose up -d
```

Then read the setup code from the log, open `http://YOUR-SERVER:8080` and create the first login.

```bash
docker compose logs straightline
```

Straightline speaks plain HTTP. For HTTPS, put it behind the proxy you already use, and have the proxy pass on the `Host` header and set `X-Forwarded-Proto`. If it can't pass on `Host`, set `STRAIGHTLINE_URL` to the address people use, so invite links are right.

## Bring in your money

- **From your bank, by itself.** [SimpleFIN](https://bridge.simplefin.org) connects to US banks for about $15 a year. Make an account there, add your banks, create a setup token and paste it at Accounts. Straightline then asks for new data once a day.
- **From files.** Import CSV or OFX files that you download from any bank.

SimpleFIN gives Straightline a link that can read your balances and transactions, and can't move money. Straightline encrypts that link with the key in `STRAIGHTLINE_KEY_FILE`. The only requests it makes to the internet are to SimpleFIN, and only after you connect it.

If the key is lost, everything else still works, and Accounts says what to do. Either connect again with a new token, or put the saved key back. For that, save it in a file named `straightline.key`, then:

```bash
docker run --rm -i -v straightline_keys:/keys alpine:3.22 sh -c 'cat > /keys/straightline.key' < straightline.key
```

```bash
docker compose restart straightline
```

## Subscriptions and bills

Straightline finds charges that repeat every week, two weeks, month, three months or year, including bills with a different amount each time. Subscriptions asks you to check the list, then tells you about new ones, higher prices, missed charges, yearly renewals, services that overlap, and charges after you cancel. You can add free trials by hand.

Yearly charges need more than a year of history. Banks often send only 90 days through SimpleFIN, so import an older file for those. Straightline helps you cancel, but it can't cancel anything for you.

## Net worth and spending

Net worth adds up every account that counts, over any time and by month. Spending shows each month by category, without moves between your own accounts or card payments.

An account from a file may have no balance yet. If the file has a running balance that adds up, Straightline uses it. If not, open the account and enter what your bank shows. Between balances, Straightline works out the rest from transactions. You can also add a house, a car, cash or a loan by hand, and update what it's worth when you like.

## Calendar and forecast

Calendar shows when bills and paydays fall, and what each checking and savings account will probably hold for up to three months. The forecast starts from the latest balance and counts bills, regular income, regular transfers and card payments, and average everyday spending. It's an estimate: it can't know about one-off costs.

Each person can make a secret link that adds the bills to Apple Calendar, Google Calendar or any other app that reads iCalendar feeds. The link shows each bill’s name, date, amount and paying account, and nothing else. Google reads it from the internet, so that only works if your server can be reached from there.

## Budget and goals

The budget has three parts. **Fixed** is your bills and subscriptions, which Straightline fills in. **Occasional** is for costs such as trips and gifts: set something aside each month, and what you don't spend carries over. **Flexible** is one number for everything else. You choose which categories go where.

A savings goal follows an account's balance, or the amounts you enter by hand.

## Alerts

Alerts tell you when you go over budget, when a large charge comes in, before a bill is due, and when a subscription changes. Choose what to hear about on the Alerts page, and add the places they go:

- **Email**, through your own mail account or server. Passwords are only ever sent over an encrypted connection.
- **ntfy**, on ntfy.sh or your own server.
- **Webhook**, which posts JSON like this to an address you choose:

```json
{
  "app": "straightline",
  "event": "alerts",
  "title": "Large charge: $640.00",
  "text": "Roof Repair, on December 24 from Everyday Checking.",
  "alerts": [
    {
      "id": 12,
      "kind": "large",
      "title": "Large charge: $640.00",
      "text": "Roof Repair, on December 24 from Everyday Checking.",
      "link": "https://money.example.com/transactions/481"
    }
  ]
}
```

`event` is `test` for a test. `kind` is `over_budget`, `large`, `bill` or `change`. Links are only there if you set `STRAIGHTLINE_URL`. If something can't be reached, Straightline tries again for three days, so an alert can very rarely arrive twice.

Alerts go out between 8 AM and 10 PM in the time zone set with `TZ`. They name payees, accounts and amounts, so send them only to places you trust. Addresses, tokens and passwords are encrypted with the key file.

## Settings

| Variable | Default in Docker | What it is |
| --- | --- | --- |
| `STRAIGHTLINE_DATA_DIR` | `/data` | The database and its backups |
| `STRAIGHTLINE_KEY_FILE` | `/keys/straightline.key` | The encryption key, created on first start |
| `STRAIGHTLINE_BIND` | `0.0.0.0` | Address to listen on |
| `STRAIGHTLINE_PORT` | `8080` | Port to listen on |
| `STRAIGHTLINE_URL` | none | Address for invite links and links in alerts |
| `TZ` | `UTC` | Time zone for dates and alerts |

## Reset a password

There is no reset email. This asks for a new password and signs that person out everywhere:

```bash
docker compose exec straightline straightline reset-password jon
```

## Backups

Before an update changes the database, Straightline copies it to `/data/backups`. If the copy fails, the update stops and nothing is changed. Backups never include the key.

To go back to one, stop Straightline and see which copies there are:

```bash
docker compose down
```

```bash
docker run --rm -v straightline_data:/data alpine:3.22 ls /data/backups
```

Put the one you want in place, with its name instead of `BACKUP.db`. The database it replaces is kept as `before-restore.db`:

```bash
docker run --rm -v straightline_data:/data alpine:3.22 sh -c 'cd /data && cp -p backups/BACKUP.db restored.db && for f in "" -wal -shm; do [ ! -e straightline.db$f ] || mv straightline.db$f before-restore.db$f; done && mv restored.db straightline.db'
```

Then start the version of Straightline that made the backup. A newer version updates the database again.

## Develop

You need Rust and nothing else. This runs the server on port 8080, with its files in `data` and `keys`:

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

- Every route goes through `src/web/mod.rs`. Anything that isn't a plain read needs a form token, and everything in the `private` router needs a login.
- Change the database by adding a file to `migrations`. Never edit one that has been released.
- Money is always `money::Money`: whole cents and a currency code, never a floating point number.
- Providers add transactions only through `import::import`, which removes duplicates and keeps the original records.
- A bank connection is a provider that returns `sync::Fetched`, like `src/simplefin.rs` does. `src/sync.rs` saves it and decides when to ask again. Never put an access link in an error or a log.
- File formats live in `src/files`. A value that can't be read exactly is reported to the person, never guessed at or dropped in silence.
- Use only synthetic data in the repository and tests.

## Third-party files

`assets/htmx.min.js` is [htmx](https://htmx.org) (0BSD). The fonts are [Geist and Geist Mono](https://github.com/vercel/geist-font) (OFL 1.1, in `assets/fonts/OFL.txt`). The icons in `src/ui.rs` are from [Lucide](https://lucide.dev) (ISC).
