---
title: Alerts
summary: What Straightline can tell you about, and where it can send the messages.
keywords: notification, email, ntfy, webhook, reminder, smtp, large charge, json
---

Alerts tell you about events that need your attention. To set them, open **Settings**, then **Alerts**. To add a destination, refer to [Send alerts to your phone or email](../guides/send-alerts.md).

## Types of alerts

| Alert | When Straightline sends it |
| --- | --- |
| More than your spending | You spent more than the [spending pile](two-piles.md) holds. You get one alert in each pay period. |
| Large charges | A charge is equal to your limit or more. Known recurring payments and charges in other currencies do not count. |
| Upcoming recurring payments | A payment is due soon, and its reminder is on. |
| Changes in recurring payments | A price increases, or a charge is new or missed. A yearly renewal or the end of a trial is near. A company charges you after you cancelled. |

You can set the limit for a large charge. You can also set how many days before the due date you get a reminder.

## When alerts go out

Alerts go out from 8 AM to 10 PM. The time zone is the value of `TZ` on your server. If there is more than one alert, Straightline can put them in one message.

If a destination does not answer, Straightline tries again for three days. In rare cases, you can get the same alert two times.

## Privacy

Alerts contain the names of payees and accounts, and amounts. Send them only to places that you trust. Straightline encrypts the addresses, tokens and passwords of your destinations.

## Webhook format

A webhook gets a `POST` request with JSON:

```json
{
  "app": "straightline",
  "event": "alerts",
  "title": "Large charge: $640.00",
  "text": "Roof Repair, on December 24 from Everyday Checking.",
  "alerts": [
    {
      "id": 12,
      "kind": "large",
      "title": "Large charge: $640.00",
      "text": "Roof Repair, on December 24 from Everyday Checking.",
      "link": "https://money.example.com/transactions/481"
    }
  ]
}
```

- `event` is `alerts`, or `test` for a test message.
- `kind` is `over_budget`, `large`, `bill` or `change`.
- `link` is there only if you set `STRAIGHTLINE_URL` on your server.
