---
title: Count loan payments as spending
summary: Transfers and card payments are not spending, but loan and mortgage payments are.
status: proposed
date: 2026-12-26
keywords: transfer, mortgage, credit card, card payment
---

## Context

A payment from checking to a card moves money between two accounts. The purchases on the card counted before. If the payment also counts, the app counts the same money two times. But a payment can also decrease an older balance, and this money is then not available for other things.

A loan is different. The app does not see the purchase that the loan paid for.

## Decision

- Two transactions that match are a transfer. They count as neither spending nor income.
- They match if the amounts are equal, the days are not more than 5 days apart, and one description sounds like a transfer.
- The part of a card payment that decreases an older balance is not spending. It is in the amount for cards and loans in the [plan](../features/plan.md).
- The payment of a loan or a mortgage counts as spending. [Loans are next to the cards in the plan](0013-loans-in-the-plan.md) tells where the plan shows it.

## Alternatives

- **Match by amount only.** Two different transactions can have the same amount on the same day. The app would hide real spending.
- **Count loan payments as transfers.** The monthly total would then not include one of the largest costs of a household.

## Consequences

- If a bank uses an unusual description, the app can miss a transfer. A person can correct it.
- The part of a loan payment that reduces the debt also counts as spending.
