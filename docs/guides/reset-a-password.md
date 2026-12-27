---
title: Reset a password
summary: What to do if you do not know your password.
keywords: forgot, forgotten, login, locked out, sign in, username
---

If you know your password, open **Settings**, select your name, and change it there.

If you do not know it, a person with access to the server must reset it. Straightline does not send email for this.

1. Run this command on the server. Replace `alex` with the username.

   ```bash
   docker compose exec straightline straightline reset-password alex
   ```

2. Enter the new password two times.
3. Sign in with the new password.

The command signs the person out of all browsers. It does not change the other data.
