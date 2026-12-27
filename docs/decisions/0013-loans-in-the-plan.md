---
title: Loans are next to the cards in the plan
summary: Car loans, HELOCs and mortgages are in the group Credit Cards & Loans, and not in Bills & Recurring.
status: proposed
date: 2026-12-27
keywords: loan, mortgage, HELOC, property value, equity, delete account, income
---

## Context

The plan had a section for each card. The payment for a loan was one of the bills. The owner asked for a group “Credit Cards & Loans”, so that car loans and HELOCs are not the same as subscription payments. The owner also asked for mortgages in this group, with a property value next to the loan.

## Decision

- Loans, mortgages and HELOCs are in the group with the cards. Their payments are not in **Bills & Recurring**.
- A mortgage or a HELOC can have a property. The property is an account, so that the net worth counts it one time.

These details are part of the code, but the owner did not confirm them yet:

- A person can select the payment for a loan. If nobody selected it, the app finds it by equal amounts, or by the name of the loan.
- The **Recurring** page continues to show the payment, because its alerts and the calendar need it.
- The full payment for a loan counts, and not only the part that decreases the debt.
- What people borrow from a HELOC does not decrease the amount that is safe to spend. If they move it to checking, it is not income, but they can spend it.
- If a person deletes a synced account, the app remembers its ID and its name, so that the next sync does not add it again.

## Alternatives

- **Keep the payment in both groups.** The plan would subtract the same money two times.
- **Save the property value as a part of the loan.** A person who added the house before would then have it two times in the net worth.
- **Count new spending on a HELOC like new spending on a card.** The plan would then hold the full amount from one paycheck, but people pay a HELOC back over years.

## Consequences

- A person who adds a loan manually must select its payment one time.
- The estimate for a mortgage is too early if the payment includes taxes and insurance.
