---
title: One look for all pages, with colors that each person selects
summary: Plan, Recurring, Accounts and Income start with one number and a chart, and each person selects light or dark and an accent color.
status: proposed
date: 2026-12-27
keywords: design, theme, dark mode, accent, font, Hanken Grotesk, chart, plan, recurring, accounts, income, net worth, layout
---

## Context

The owner did not like the look of the app, and asked for different designs of the **Plan** page. The owner then approved new designs for **Plan** and **Recurring**, in light and in dark. After that, the owner said that the designs for **Accounts** and **Income** look good. The owner asked for less information that is not necessary, at comfortable sizes.

## Decision

- **Plan**, **Recurring**, **Accounts** and **Income** start with one large number and a chart. The details are below the chart.
- The switch for each recurring payment is in its details, and not in the list.
- The list on **Recurring** does not show payments for loans, because **Plan** shows them with their loans. This replaces that part of [Loans are next to the cards in the plan](0013-loans-in-the-plan.md).
- **Plan** does not show the subtraction after each group, or how a balance changed. This replaces the order of the page in [Plan is the first page, and each card has its own payment](0012-plan-first-with-card-payments.md). **How this adds up** shows the full calculation.
- Each person selects light or dark, and one accent color that light and dark share. The app starts with violet. At first, each person selected a color for light and a different one for dark. The owner said that this control is not necessary.
- The icon of the app is the logo in white on violet. It does not change with the accent color.
- The font is Hanken Grotesk. It is part of the program, as the other files are.

These details are part of the code, but the owner did not confirm them yet:

- **Accounts** shows the net worth of each month, and there is no separate page for it. The old address goes to **Accounts**. This redirect is temporary, so that the page can come back.
- **Accounts** does not show the total of each group of accounts for earlier months, as the old page did.
- **Not income** marks the entry as a transfer, because the app already has that decision for each transaction.
- All other pages use the new menu, font, colors and corners. Their layouts stay the same until they have designs.
- The cost at the top of **Recurring** does not include payments for loans.
- **Remind me before it’s due** changes the type of the payment, because that type already controls the alerts.

## Alternatives

- **Change only the two pages.** The app would then look like two different apps.
- **One look for the full household.** A person who needs dark pages would change them for all others.

## Consequences

- Each new page must operate in light and in dark, with each accent color.
- A new color needs a value for light and a value for dark.
