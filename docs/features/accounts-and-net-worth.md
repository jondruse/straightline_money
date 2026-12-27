---
title: Accounts and net worth
summary: Which accounts Straightline can track, and how it calculates what you own and owe.
keywords: balance, house, car, cash, loan, mortgage, assets, debt, currency, delete, remove, HELOC, property value
---

The **Accounts** page shows your net worth, and all your accounts with their balances. An account can come from [bank sync](bank-sync.md) or from a [file](file-import.md). To add an account manually, such as a house, a car, cash or a loan, select **Add one**.

Select an account to open its details. They show the balance at the end of each of the last six months. There you can change the type or the name, or set **Count it** to off. An account that is off stays in the list, but it does not count.

An account has one of these types: checking, savings, credit card, loan, mortgage, HELOC or credit line, property, or something else.

Loans, mortgages and HELOCs are also in the [plan](plan.md#loans). There you can connect a mortgage to the property that it is for.

## Balances

A connected account gets its balance from the bank. You cannot change that balance manually.

For all other accounts, enter the balance of today in the details of the account. To enter a balance for an earlier day, or to delete a balance, select **All balances**. For a card, a loan or a mortgage, enter the amount that you owe. Transactions after that day change the balance. This does not apply to loans, mortgages and property.

An account without a balance does not count in your net worth. The app shows which accounts do not count.

If the balance of a connected account is more than three days old, the list shows its day.

## Net worth

Net worth is the value of all that you own, minus all that you owe. The chart on **Accounts** shows it at the end of each month, for a maximum of 12 months. If you changed the value of a property in that time, the chart shows the largest change. **Overview** shows a chart that you can set to different periods.

Straightline does not know the balance of each day. It calculates the days between two known balances from the transactions. For loans, mortgages and property, it uses the last known balance.

Before the first known day of an account, Straightline uses the first known balance. Thus, an account that you add does not look like a sudden increase.

## Currency

Reports use the main currency only. The main currency is the one that most of your transactions use. The app shows how many accounts have a different currency.

## Delete an account

Open the details of the account, and select **Delete**. The app then shows what Straightline will delete:

- The transactions and balances of the account.
- The recurring payments that only this account pays.
- The amounts that you selected for this card or loan in the plan.
- The amount that you saved for a goal, if the goal uses this account. The goal stays.
- The property value of a loan, if the account is the property.

To continue, select **Delete this account**. You cannot undo this step. [Backups](backups.md) from before this step still contain the account.

If you want to keep the history, set **Count it** to off.

If the account is from bank sync, the next sync does not add it again. To get it back, find it below **Deleted** on the **Accounts** page, and select **Sync it again**. You get only the history that the bank still sends.
