---
title: Recurring payments
summary: How Straightline finds rent, bills and subscriptions, and what it tells you about them.
keywords: subscriptions, bills, rent, trial, renewal, price increase, cancel, loan payment
---

A recurring payment comes again after a regular time. Rent, bills and subscriptions are examples. You can see them on the **Recurring** page.

## The page

The large number at the top is the cost of all recurring payments for one month. It does not include the payments for loans.

The chart shows the next five weeks. Each bar is the total of the payments on that day, and a dashed line shows each payday that Straightline expects. Click a bar to see the details of its largest payment.

The list has two parts: the payments before the next payday, and the payments after it. The total of the first part is the money that must still go out in the [plan](plan.md). If Straightline does not know your payday yet, the list uses the end of the month.

Click a payment to see its last charges and to change it. You can also do this on [Plan](plan.md#bills--recurring), but there you cannot select **I cancelled it**.

- **Count it in my plan:** if you set this to off, the payment is not in the plan. It moves to **Not counted**, where you can set it to on again.
- **Remind me before it’s due:** you get an [alert](alerts.md) before the payment is due.
- **Edit:** you can change all the data that you recorded.
- **I cancelled it:** the payment moves to **Cancelled**.

## How Straightline finds them

After each import and each sync, Straightline looks for charges that repeat. It finds these times:

- Weekly
- Every two weeks
- Monthly
- Every three months
- Yearly

The amount can be different each time. If the pattern is not clear, Straightline asks you in **Worth a look**. A payment that is not clear does not count until you select **Track it**.

A yearly payment needs more than one year of history. Bank sync gives approximately 90 days. To find yearly payments, [import an older file](file-import.md).

You can also add a payment manually. This is useful for rent, or for a free trial that did not charge you yet.

## What it tells you

**Worth a look** shows a message when one of these things occurs:

| Message | When it shows |
| --- | --- |
| A price increase | A charge is higher than before, for a payment that is usually the same |
| A new payment | Straightline finds a payment for the first time |
| A missed charge | The charge did not come when it was due |
| A yearly renewal | 30 days before the date |
| The end of a free trial | 7 days before the date |
| A charge after you cancelled | A cancelled payment charges you again |

You can also get these messages as [alerts](alerts.md).

## What you can record

Click a payment, then **Edit**. You can record this data:

- The category
- The person who uses it
- The end date of a free trial
- The address of the page where you can cancel it
- Your notes

## Payments for a loan

A payment for a loan is not in the list, the chart or the cost. It counts with [the loan](plan.md#loans) in the plan. To select which payment goes to a loan, click the pencil on the loan on the **Plan** page. If a loan payment needs your attention, **Worth a look** still shows it.

## If you delete an account

If a payment has no charges after you [delete an account](accounts-and-net-worth.md#delete-an-account), the page does not show it. If the charges come back, for example after an import, Straightline uses your earlier choices again.

## If you cancel a payment

Straightline cannot cancel a payment for you. Cancel it with the company. Then select **I cancelled it** in Straightline. If the company charges you again, Straightline tells you.

## Related

- [Plan until payday](plan.md)
- Changelog: [A new look](../changelog/2026-12-27-new-look.md)
- [Calendar and forecast](calendar-and-forecast.md)
