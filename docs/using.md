# Using Straightline

## Bring in your money

- **From your bank, by itself.** [SimpleFIN](https://bridge.simplefin.org) connects to US banks for about $15 a year. Make an account there, add your banks, create a setup token and paste it at Accounts. Straightline then asks for new data once a day.
- **From files.** Import CSV or OFX files that you download from any bank.

SimpleFIN gives Straightline a link that can read your balances and transactions, and can't move money. Straightline encrypts that link with the key in `STRAIGHTLINE_KEY_FILE`.

## Left to spend

Home starts with what's left to spend: the money in your checking accounts, minus what will leave them before your next payday. You can switch it to the end of the month. The sum is shown, so you can check it:

- **Bills and subscriptions** that checking pays. Those on a credit card are listed too, but only the card payment is taken out, so nothing counts twice.
- **Card payments** at their usual size, if they come before payday. Anything else you owe on cards is shown, but not taken out.
- **Savings**: regular transfers, and a daily share for each goal that has a date. A goal whose account already gets regular transfers isn't taken out again. A checking account that holds a goal's money doesn't count as spending money.
- **Pay** only counts when you look past payday, and only once it's due to arrive. If bills would come before the pay, Home shows the lowest amount on the way.

Amounts that change are estimates from the last few. Everyday spending isn't taken out, because that's what the number is for.

## Subscriptions and bills

Straightline finds charges that repeat every week, two weeks, month, three months or year, including bills with a different amount each time. Subscriptions asks you to check the list, then tells you about new ones, higher prices, missed charges, yearly renewals, services that overlap, and charges after you cancel. You can add free trials by hand.

Yearly charges need more than a year of history. Banks often send only 90 days through SimpleFIN, so import an older file for those. Straightline helps you cancel, but it can't cancel anything for you.

## Net worth and spending

Net worth adds up every account that counts, over any time and by month. Spending shows each month by category, without moves between your own accounts or card payments.

An account from a file may have no balance yet. If the file has a running balance that adds up, Straightline uses it. If not, open the account and enter what your bank shows. Between balances, Straightline works out the rest from transactions. You can also add a house, a car, cash or a loan by hand, and update what it's worth when you like.

## Calendar and forecast

Calendar shows when bills and paydays fall, and what each checking and savings account will probably hold for up to three months. The forecast starts from the latest balance and counts bills, regular income, regular transfers and card payments, and average everyday spending. It's an estimate: it can't know about one-off costs.

Each person can make a secret link that adds the bills to Apple Calendar, Google Calendar or any other app that reads iCalendar feeds. The link shows each bill’s name, date, amount and paying account, and nothing else. Google reads it from the internet, so that only works if your server can be reached from there.

## Budget and goals

The budget has three parts. **Fixed** is your bills and subscriptions, which Straightline fills in. **Occasional** is for costs such as trips and gifts: set something aside each month, and what you don't spend carries over. **Flexible** is one number for everything else. You choose which categories go where.

A savings goal follows an account's balance, or the amounts you enter by hand.

## Alerts

Alerts tell you when you go over budget, when a large charge comes in, before a bill is due, and when a subscription changes. Choose what to hear about under Settings, Alerts, and add the places they go:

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
