# Using Straightline

## Bring in your money

- **From your bank, by itself.** [SimpleFIN](https://bridge.simplefin.org) connects to US banks for about $15 a year. Make an account there, add your banks, create a setup token and paste it at Accounts. Straightline then asks for new data once a day.
- **From files.** Import CSV or OFX files that you download from any bank.

SimpleFIN gives Straightline a link that can read your balances and transactions, and can't move money. Straightline encrypts that link with the key in `STRAIGHTLINE_KEY_FILE`.

## Two piles: allocated and spending

Every payday, your income goes into two piles:

- **Allocated** is what already has a place to go before the next payday: bills, rent, subscriptions and other recurring payments, on any account or card. Planned savings are in it too: regular transfers to savings, and a daily share for each goal that has a date.
- **Spending** is the rest: your income since the last payday, minus what's allocated until the next one. Every other purchase counts down from it on the day you make it, whether you pay from checking or with a card.

Home shows what's left to spend, with the whole sum. Budget shows everything in both piles, and earlier pay periods.

- Paying off a credit card doesn't count, because its purchases already did.
- Income is what arrived in your checking accounts. A checking account that holds a goal's money is left out.
- Your payday is the day your largest regular income arrives. Until Straightline has seen it a few times, the piles go by the month.
- What's left doesn't carry over. If pay is late, the period goes on until it arrives.
- If you enter a balance and checking holds less than the number says, Home warns you.

Amounts that change are estimates from the last few.

## Recurring

Straightline finds charges that repeat every week, two weeks, month, three months or year, including ones with a different amount each time. Recurring asks you to check the list, then tells you about new ones, higher prices, missed charges, yearly renewals, services that overlap, and charges after you cancel. You can add rent, bills and free trials by hand.

Yearly charges need more than a year of history. Banks often send only 90 days through SimpleFIN, so import an older file for those. Straightline can't cancel anything for you, but once you mark something as cancelled, it tells you if it charges you again.

## Net worth and spending

Net worth adds up every account that counts, over any time and by month. Spending shows each month by category, with recurring payments as one separate sum, and without moves between your own accounts or card payments.

An account from a file may have no balance yet. If the file has a running balance that adds up, Straightline uses it. If not, open the account and enter what your bank shows. Between balances, Straightline works out the rest from transactions. You can also add a house, a car, cash or a loan by hand, and update what it's worth when you like.

## Calendar and forecast

Calendar shows when bills and paydays fall, and what each checking and savings account will probably hold for up to three months. The forecast starts from the latest balance and counts bills, regular income, regular transfers and card payments, and average everyday spending. It's an estimate: it can't know about one-off costs.

Each person can make a secret link that adds the bills to Apple Calendar, Google Calendar or any other app that reads iCalendar feeds. The link shows each bill’s name, date, amount and paying account, and nothing else. Google reads it from the internet, so that only works if your server can be reached from there.

## Goals

A savings goal follows an account's balance, or the amounts you enter by hand.

## Alerts

Alerts tell you when you spend more than is there until payday, when a large charge comes in, before a bill is due, and when a recurring payment changes. Choose what to hear about under Settings, Alerts, and add the places they go:

- **Email**, through your own mail account or server. Passwords are only ever sent over an encrypted connection.
- **ntfy**, on ntfy.sh or your own server.
- **Webhook**, which posts JSON like this to an address you choose:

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

`event` is `test` for a test. `kind` is `over_budget`, `large`, `bill` or `change`. Links are only there if you set `STRAIGHTLINE_URL`. If something can't be reached, Straightline tries again for three days, so an alert can very rarely arrive twice.

Alerts go out between 8 AM and 10 PM in the time zone set with `TZ`. They name payees, accounts and amounts, so send them only to places you trust. Addresses, tokens and passwords are encrypted with the key file.
