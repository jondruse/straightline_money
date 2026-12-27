---
title: Bank sync
summary: How Straightline gets data from your bank through SimpleFIN.
keywords: simplefin, connect, token, automatic, connection, disconnect, daily
---

[SimpleFIN](https://bridge.simplefin.org) is a separate service that connects to US banks. It costs approximately $15 a year, and you pay the service directly. To start, refer to [Connect a bank](../guides/connect-a-bank.md).

## What Straightline can see

SimpleFIN gives Straightline a link that can read balances and transactions. The link cannot move money. Straightline does not see the password for your bank.

Straightline encrypts the link before it saves it. The [key](../decisions/0006-privacy-and-encryption.md) is in a different file from the database.

## When it gets data

Straightline gets new data one time each day. To get data immediately, open **Accounts** and select **Check now**. You can do this a maximum of 16 times in one day, because SimpleFIN has a limit.

The first sync gets approximately 90 days of history. For older transactions, [import a file](file-import.md).

## Accounts

SimpleFIN does not send the type of an account. Straightline uses the name to find the type, so make sure that each type is correct. You can also set **Count it** to off. Straightline does not count that account.

If you [delete an account](accounts-and-net-worth.md#delete-an-account), the next sync does not add it again.

If you have the same account from a file, you can combine the two accounts. Open the details of the synced account, and select **Already here from a file?** Your categories stay, and duplicates are removed. You cannot undo this step.

## Pending transactions

A bank can send a transaction before it is complete. When the bank completes the transaction, Straightline updates the first entry. It does not add a second one.

## If there is a problem

**Accounts** shows a message below **Worth a look** when a connection does not operate. The message tells you what to do. For some problems, you must sign in to your bank again at SimpleFIN. If the server cannot get an answer, Straightline tries again.

## If you disconnect

To stop the sync, select **Disconnect** on **Accounts**. Your accounts and transactions stay, but they get no new data. Also disable the connection at SimpleFIN.
