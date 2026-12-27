---
title: Plan replaces Overview, and each person has a menu
summary: Plan is the only first page, and the name of the person opens a menu with their profile, the household and the sign-out button.
status: proposed
date: 2026-12-27
keywords: overview, home, first page, logo, menu, navigation, household, profile, sign out, empty
---

## Context

The logo opened **Overview** when there were no accounts, but **Overview** was the second link in the menu. The **Household** button at the bottom opened a page of the settings. The owner did not like these two things. The owner then said to merge **Overview** and **Plan**, and to show the first steps on **Plan** when it is empty.

## Decision

- The logo and the first page after a login are always **Plan**.
- When there are no accounts, **Plan** shows how to bring in money.
- **Plan** shows the result of a file import, and the full calculation of the amount that is safe to spend.

These details are part of the code, but the owner did not confirm them yet:

- The old address of **Overview** goes to **Plan**. This redirect is temporary, so that the page can come back.
- The chart of the spending in this month is gone. No other page shows it. The other parts of **Overview** are on **Accounts**, **Recurring** and **Transactions**.
- The name of the person replaces **Household** and **Sign out** at the bottom of the menu. It opens a small menu with the profile, the people in the household, light or dark, and the sign-out button.
- On a phone, **Accounts** has the place of **Overview** in the bar at the bottom.

## Alternatives

- **Keep Overview, and change only the logo.** Two pages would then show almost the same data.

## Consequences

- A new message for all people must be on **Plan**, because there is no other summary.
- The small menu uses a function of the browser that needs Safari 17, Chrome 114, Firefox 125 or later.
