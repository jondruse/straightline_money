---
title: Transactions and categories
summary: How Straightline sorts transactions, and how it finds transfers.
keywords: rules, payee, search, filter, transfer, sort, credit card payment, refund
---

The **Transactions** page shows each movement of money in your accounts. You can search for a payee or an amount. You can also filter by account, category and month.

## Categories

Each transaction can have one category. Straightline starts with 15 categories, such as Groceries, Housing and Income. You can add, rename and delete categories.

If you delete a category, its rules are deleted too. Its transactions stay, without a category.

## How a transaction gets its category

Straightline uses the first of these that applies:

1. The category that you selected.
2. The rule with the longest text that agrees with the payee.
3. The category in the data from the bank.

A rule applies to new transactions and to old transactions. It does not change a category that you selected.

## Rules

A rule has a text and a category. If the name of the payee contains the text, the transaction gets the category. The text must have a minimum of 2 characters.

When you select a category for a transaction, you can make a rule for that payee at the same time. To see all the rules, open **Settings**, then **Categories and rules**.

## Transfers

A transfer is money that moves between two accounts of the household. The payment of a credit card is also a transfer. A transfer is not spending and not income.

Straightline marks two transactions as a transfer when all of these are true:

- The amounts are equal, and one goes out while the other comes in.
- They are in different accounts.
- There are 5 days or fewer between them.
- One of the descriptions contains a word such as “transfer” or “payment”, or the name of the other account.

If Straightline makes a mistake, open the transaction and select the correct category. To mark a transfer manually, select **Transfer**.

The payment of a loan or a mortgage is not a transfer. In the plan, it counts with [the loan](plan.md#loans). To connect one payment to a loan, open the transaction, and select the loan at **Payment for a loan**.

Money that you move from a HELOC to a different account is a transfer.

## Income and refunds

Money that comes in without a category counts as income. If you give a refund a spending category, the refund makes the spending in that category smaller. The [Income](income.md) page shows what counts as income.

## Related

- Decision: [Count loan payments as spending](../decisions/0008-transfers-and-loan-payments.md)
