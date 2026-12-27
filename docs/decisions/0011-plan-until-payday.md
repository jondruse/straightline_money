---
title: Plan four amounts until payday
summary: Income goes to allocated payments, savings, card pay-down and money that is safe to spend.
status: accepted
date: 2026-12-27
supersedes: 0007
keywords: budget, two piles, credit card, debt, pay down, save, categories
---

## Context

The app had two piles, allocated and spending. A card payment was not in one of them. The owner said that this money is not available for other things. The owner also said that other apps lose people when they must give categories to transactions.

People want to decrease the balance of their cards, but this is sometimes difficult.

## Decision

The app helps a household to plan until the next paycheck. The plan has four amounts:

- How much is allocated to bills and recurring payments.
- How much the household can save.
- How much it can pay down on its credit cards.
- How much it can safely spend.

The app assumes that people want lower card balances, and it shows how the balances change.

These details are part of the code, but the owner did not confirm them yet:

- A person types the amounts to save and to pay down. They stay the same until the person changes them.
- A purchase counts on the day that it occurs. The amount to pay down is for the balance before that.
- A payment above the plan does not decrease the amount that is safe to spend.
- The amount that is safe to spend is not larger than the money in checking after all planned payments.
- Income is the pay that arrived since the last payday. The largest regular income sets the payday.
- Money that is left does not move to the next plan.

## Alternatives

- **Count each card payment in full.** The purchases on the card then count two times.
- **Ignore card payments.** The app did this before. It hid money that a person cannot use for other things.
- **A budget for each category.** It operates only if people sort their transactions.

## Consequences

- The plan is useful without categories.
- The page can tell people how much to pay to their cards.
- A person who always pays the full balance does not need the amount to pay down.
- For the history of a balance, the app must know the balance of the card.
