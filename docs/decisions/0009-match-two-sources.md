---
title: Match transactions from two sources by day and amount
summary: If a file and a connection contain the same transaction, it counts one time.
status: proposed
date: 2026-12-26
keywords: duplicates, merge, combine, file, sync
---

## Context

An account can get data from a file and from bank sync. The two sources use different IDs, and frequently also different descriptions and days.

## Decision

A new transaction matches an existing one from a different source if the account and the amount are equal, and the days agree:

- For a file, the day must be the same.
- For bank sync, the days can be 1 day apart.
- For bank sync with the same description, the days can be 4 days apart.

Each existing transaction can match only one new transaction from the same source.

## Alternatives

- **Compare only the descriptions.** Banks change the descriptions, so the app would add many duplicates.
- **Ask the person about each match.** This is exact, but it is too much work for a long history.

## Consequences

- A person can start with a file and connect the bank later.
- In rare cases, two real purchases with the same amount and day can count as one, if each source contains only one of them.
