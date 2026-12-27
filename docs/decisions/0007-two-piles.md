---
title: Divide income into two piles
summary: Straightline has two piles, allocated and spending, and no budget for each category.
status: superseded
date: 2026-12-27
keywords: budget, flex budget, left to spend, recurring, subscriptions
---

## Context

The first version had a budget with three groups: fixed bills, occasional costs and one flexible amount. It also had a separate amount that was left to spend, which started from the checking balance. The owner wanted to see upcoming payments and the money that remains for spending. The owner also wanted the full app to use one simple model.

## Decision

The full app uses two piles:

- **Allocated:** bills, rent, subscriptions and other recurring payments.
- **Spending:** income minus the allocated payments that are due until the next payday.

The app uses the word “recurring” for all payments that repeat. It does not use “subscriptions” as the name for them.

These details are part of the code, but the owner did not confirm them yet:

- Income is the pay that arrived since the last payday. It is not the checking balance.
- A purchase counts when you make it, and not when you pay the card.
- Regular transfers to savings, and goals with a date, are allocated.
- The largest regular income sets the payday.
- Money that is left does not move to the next pay period.

## Alternatives

- **The budget with three groups.** We built it and then removed it. It needed more explanation, and it did not answer the main question.
- **The checking balance minus the payments that are due.** We built it and then replaced it. It needs a correct balance, and it does not include purchases on a card.

## Consequences

- One amount tells the household what it can spend.
- The amount can be very different between pay periods, if a large payment is due in only one of them.
- The tables of the old budget are still in the database, but the app does not use them.
