# MQTT connections and sessions

## Open and use

Select MQTT 3.1.1 or 5 and TCP, TLS, WS, or WSS. WebSockets need a path (often /mqtt); TLS/WSS needs a trusted PEM CA. Create a subscription and wait for acknowledgment before publishing. Select a subscription to filter messages, or edit its color and alias.

## Things to know

The EMQX preset fills a draft without connecting. Never send sensitive data to a public broker. Receive format affects previews only. MQTT 5 adds session expiry and advanced subscription options.

![MQTT connections and messages screen](../images/mqtt.jpg)
