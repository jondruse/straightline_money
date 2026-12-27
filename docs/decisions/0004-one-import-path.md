---
title: Use one import path for all data
summary: Each source of transactions uses the same code to remove duplicates and keep records.
status: accepted
date: 2026-12-26
keywords: provider, duplicates, deduplication, simplefin, csv, ofx
---

## Context

Transactions come from files and from bank sync. Other sources can come later, for other countries. The same transaction can arrive many times.

## Decision

Each source is a provider. A provider only changes its data into a standard form. Then `import::import` does the remaining work for all providers:

- It finds duplicates by the account and by the ID from the provider.
- It keeps the original record.
- It updates a pending transaction when the bank completes it.

## Alternatives

We wrote this record after the decision. The usual other option is separate code for each source. Each source would then need its own code to find duplicates, and its own tests.

## Consequences

- A person can import the same file again without an effect.
- A new provider does not change the core of the app.
- All providers must give each transaction a stable ID.
