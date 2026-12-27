---
title: Send alerts
summary: How to get alerts by email, on your phone through ntfy, or through a webhook.
keywords: notification, email, smtp, ntfy, webhook, phone, home assistant, n8n
---

Without a destination, alerts show only in the app. You can add more than one destination.

## Select the alerts

1. Open **Settings**, then **Alerts**.
2. Select the events that you want to know about.
3. Select **Save**.

[Alerts](../features/alerts.md) explains each type.

## Add an email address

You need a mail account that can send email. Many mail services need an app password here, not your usual password.

1. Open **Settings**, then **Alerts**, and select **Email**.
2. Enter the address that gets the alerts.
3. Enter the address, mail server, username and password of the account that sends them.
4. Select **Add and send a test**.
5. Make sure that the test message arrives.

## Add ntfy

ntfy sends notifications to your phone. You can use ntfy.sh or your own ntfy server.

**Caution: On ntfy.sh, all people who know the name of a topic can read it. Use a name that is difficult to guess.**

1. Subscribe to a topic in the ntfy app on your phone.
2. In Straightline, open **Settings**, then **Alerts**, and select **ntfy**.
3. Enter the address of the topic.
4. If the topic needs an access token, enter the token.
5. Select **Add and send a test**.
6. Make sure that the test message arrives.

## Add a webhook

A webhook sends JSON to an address, such as Home Assistant or n8n. Refer to [Webhook format](../features/alerts.md#webhook-format).

1. Open **Settings**, then **Alerts**, and select **Webhook**.
2. Enter the address.
3. Select **Add and send a test**.
4. Make sure that the test message arrives.

## Add links to the alerts

Alerts contain links only if Straightline knows its address. Set `STRAIGHTLINE_URL`, as [Install and update](install-and-update.md#add-https) shows.
