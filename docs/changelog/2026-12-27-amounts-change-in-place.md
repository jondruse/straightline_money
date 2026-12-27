---
title: Amounts in the plan change in place
summary: The buttons on the Plan page do not refresh the page, and each click changes the amount by 25.
---

## What changed

- When you change an amount on the [Plan](../features/plan.md) page, only the numbers that are different change. The page does not refresh or move.
- Each click on **+** or **−** changes the amount by 25. Before, the last click counted two times.
- If you change an amount while the details of a card are open, the details stay open.
- If the server does not answer, the field shows the saved amount again.

## Why

The page replaced all its contents after each change, so it moved while people used the buttons. The extra change of 25 was an error.
