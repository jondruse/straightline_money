---
title: Accounts and net worth
summary: Which accounts Straightline can track, and how it calculates what you own and owe.
keywords: balance, house, car, cash, loan, mortgage, assets, debt, currency, delete, remove, HELOC, property value
---

The **Accounts** page shows all your accounts and their balances. An account can come from [bank sync](bank-sync.md) or from a [file](file-import.md). You can also add an account manually, such as a house, a car, cash or a loan.

An account has one of these types: checking, savings, credit card, loan, mortgage, HELOC or credit line, property, or something else.

Loans, mortgages and HELOCs are also in the [plan](plan.md#loans). There you can connect a mortgage to the property that it is for.

## Balances

A connected account gets its balance from the bank. You cannot change that balance manually.

For all other accounts, you can enter a balance for a day. For a card, a loan or a mortgage, enter the amount that you owe. Transactions after that day change the balance. This does not apply to loans, mortgages and property.

An account without a balance does not count in your net worth. The app shows which accounts do not count.

## Net worth

Net worth is the value of all that you own, minus all that you owe. The **Net worth** page shows it for each month. **Overview** shows a chart that you can set to different periods.

Straightline does not know the balance of each day. It calculates the days between two known balances from the transactions. For loans, mortgages and property, it uses the last known balance.

Before the first known day of an account, Straightline uses the first known balance. Thus, an account that you add does not look like a sudden increase.

## Currency

Reports use the main currency only. The main currency is the one that most of your transactions use. The app shows how many accounts have a different currency.

## Delete an account

Open the account, and select **Delete this account**. The next page shows what Straightline will delete:

- The transactions and balances of the account.
- The recurring payments that only this account pays.
- The amounts that you selected for this card or loan in the plan.
- The amount that you saved for a goal, if the goal uses this account. The goal stays.
- The property value of a loan, if the account is the property.

You cannot undo this step. [Backups](backups.md) from before this step still contain the account.

If you want to keep the history, set the account to off on the **Accounts** page. It then does not count.

If the account is from bank sync, the next sync does not add it again. To get it back, open **Deleted accounts** on the **Accounts** page, and select **Sync it again**. You get only the history that the bank still sends.
