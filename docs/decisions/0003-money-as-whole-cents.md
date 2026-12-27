---
title: Store money as whole cents
summary: An amount is a whole number of the smallest unit, with a currency code.
status: accepted
date: 2026-12-26
keywords: floating point, currency, rounding, minor units
---

## Context

Floating point numbers cannot hold many decimal amounts exactly. Small errors become visible when a program adds many amounts.

## Decision

All amounts are whole numbers of the smallest unit of the currency, such as cents. Each amount has a currency code. The type is `money::Money`. The code does not use floating point numbers for money.

## Alternatives

We wrote this record after the decision. These are the usual other options:

- **Floating point numbers.** They are not exact.
- **Decimal numbers.** They are exact, but SQLite has no decimal type.

## Consequences

- Totals are exact.
- When code divides an amount, it must also say how it rounds the result.
- Amounts in different currencies cannot be added together.
