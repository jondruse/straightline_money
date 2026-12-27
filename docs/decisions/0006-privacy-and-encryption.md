---
title: Encrypt secrets and send no usage data
summary: Secrets are encrypted with a key in a separate file, and the server contacts only what you set up.
status: accepted
date: 2026-12-26
keywords: security, telemetry, tracking, key, access link, password, csrf
---

## Context

Straightline holds the financial data of a household. It also holds links and passwords for other services.

## Decision

- Straightline encrypts bank links and alert destinations before it saves them.
- The key is in a file outside the database. A copy of the database does not contain it.
- A secret never goes into an error, a log or a page. The setup shows the key one time, so that a person can save it.
- Each page with data needs a login from the first start. The database holds passwords only as hashes.
- The server connects only to your bank provider and to your alert destinations. It does not send usage data.

## Alternatives

We wrote this record after the decision. These are the usual other options:

- **No encryption.** All people who have a backup could then read your bank data.
- **The key in the database.** A backup would then contain the lock and the key.
- **A password at each start.** This is safer, but the server could not start again without a person.

## Consequences

- Backups are safer, but a person must save the key separately.
- If the key is lost, the person must connect the bank again.
- The encryption does not include transactions and balances. A person who has the database can read them.
