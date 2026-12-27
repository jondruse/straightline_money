---
title: Add a bank provider
summary: How to connect Straightline to a new source of bank data.
keywords: simplefin, sync, region, country, plaid, integration
---

A provider gets data from one service and changes it into `sync::Fetched`. The remaining steps are the same for all providers. `src/simplefin.rs` is an example.

Today, `src/sync.rs` knows only SimpleFIN. The first new provider must also add the code that selects a provider.

1. Add a file in `src/`, adjacent to `src/simplefin.rs`.
2. Write the code that signs in to the service.
3. Change the answer of the service into `sync::Fetched`.
4. Give each transaction the ID that the service uses. This ID prevents duplicates.
5. Make sure that no error and no log contains a secret.
6. In `src/sync.rs`, select the provider by the name in the connection.
7. Write a fake server for the tests. `tests/common/bank.rs` is an example. The tests must not connect to a real bank.
8. Write tests, as in `tests/sync.rs`.
9. Update [Bank sync](../features/bank-sync.md) and [Connect a bank](../guides/connect-a-bank.md).

## Related

- Decision: [Use one import path for all data](../decisions/0004-one-import-path.md)
