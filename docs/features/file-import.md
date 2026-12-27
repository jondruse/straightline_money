---
title: File import
summary: How to add transactions from a CSV or OFX file.
keywords: csv, ofx, qfx, upload, download, duplicate, history, columns
---

You can import files from any bank. Download the file from the website of your bank, then open **Import a file** in Straightline.

Straightline reads CSV, OFX and QFX files. A file can have a maximum size of 10 MB.

## The check before the import

Straightline shows you the contents of the file before it adds them. You select the account for the transactions, or you make a new account.

A CSV file has no standard format. Thus, Straightline examines the columns and suggests a use for each one. Make sure that the suggestions are correct, and change them if necessary. Straightline can also ask you two questions:

- Is money that goes out negative or positive in this file?
- Do the dates start with the month or with the day?

If Straightline cannot read a row correctly, it does not import the row. It shows you the row number and the cause.

## Duplicates

You can import the same file again. Straightline does not add a transaction two times. You can also import files with dates that overlap.

An account can have two sources, such as a file and a connection. Straightline then compares the amounts and the days. If the two agree, they count as one transaction.

## Balances

An OFX file can contain the balance of the account. A CSV file can have a column with the balance after each transaction. Straightline uses this column only if each row adds up.

If the file has no balance, open the account and enter the amount that your bank shows. Refer to [Accounts and net worth](accounts-and-net-worth.md).

## Related

- [Bank sync](bank-sync.md)
- Decision: [Use one import path for all data](../decisions/0004-one-import-path.md)
- Decision: [Match transactions from two sources by day and amount](../decisions/0009-match-two-sources.md)
