---
title: Plan is the first page, and each card has its own payment
summary: The app opens on the plan, which has a section for bills, for each card and for savings.
status: proposed
date: 2026-12-27
keywords: home, overview, bills, recurring, credit card, minimum payment, additional payment, interest rate, goal
---

## Context

[Plan four amounts until payday](0011-plan-until-payday.md) gave the app a plan with one amount to save and one amount to pay down. The owner said that the plan must be the main thing in the app. The owner also said that each part needs a section for its own needs, and not only a table.

For each card, the owner asked for the balance, the minimum payment, the additional payment, the interest rate and the new spending.

## Decision

- The page goes from top to bottom: balance and income, bills, credit cards, savings. The amount that is safe to spend stays visible.
- The allocated payments have the name “Bills & Recurring”. The page shows only days that have a payment.
- Each card and each goal has its own amount.

These details are part of the code, but the owner did not confirm them yet:

- The app opens on **Plan**. The page that was **Home** got the name **Overview**. [Plan replaces Overview, and each person has a menu](0015-one-first-page.md) removes that page.
- A minimum payment counts only if it is due before the next payday.
- The minimum and the additional payment are both part of the card pay-down. New spending counts on the day of the purchase, and not again.
- A person types the minimum payment, the due day and the interest rate, because banks usually do not send them.
- A transfer to a savings account that the app knows is savings, also if it occurs only one time.

## Alternatives

- **Count each minimum payment immediately.** The plan then holds money for a payment that the next paycheck can make.
- **Keep one amount for all cards.** It does not tell people how much to send to each card.

## Consequences

- A person must enter the details of each card one time, and again when the minimum changes.
- The app can estimate when a card balance is paid.
- The rule for minimum payments is in one function, so it is easy to change.
