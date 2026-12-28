---
title: Pages change in place
summary: Buttons, forms and links change only the necessary parts of the screen, and do not load the full page again.
---

## What changed

- When you save, add, delete or filter, only the parts that are different change. This applies to all pages in the menu.
- The page stays at its position. Open sections stay open, and text that you did not save stays in its field.
- When you go to a different page, the menu stays and only the contents change. **Back** and **Forward** continue to operate.
- If Straightline does not answer, a message tells you that your change is possibly not saved.
- If you click a button two times, the form goes to the server only one time.

The login, the first setup and the sign-out button continue to load a full page. The first click after an update also does this.

## Why

Many actions loaded the full page again. The page then moved, and sections that were open closed.
