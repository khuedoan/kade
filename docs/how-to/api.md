# Inspect and call the workspace API

Use the CLI to inspect a request before you write a client.
Start a [workspace host](../reference/host-setup.md) and run these commands in a second shell.

## Read the request schema

```sh
kade api methods
kade api schema server.info
kade api schema window.launch
```

Find `server.info` in the method list. Compare its fields with the fields for `window.launch`.
The schema describes the JSON request. See [operation replies](../reference/api.md#operation-list) for the result.

## Read the server information

```sh
kade api request '{"op":"server.info"}'
kade api catalog
```

Check the response `code` and inspect `records`. A catalog lists the current resources.
To follow changes, run `kade api watch`, open a tab and look for the next revision.
Press **Ctrl+C** to stop the watch.

## Query another host

On a device with an existing grant, pass a saved host label to `--server`.

```sh
kade -S build api request '{"op":"server.info"}'
kade -S build api catalog
```

Use `kade hosts list` to find the label or public key. For a private route, save
the address from the publisher. A bare public key with no saved route uses
public discovery. If access fails, check the [device grant](../reference/device-access.md).

For writes, read the [launch retry rules](../reference/api.md#launches) first.
Do not repeat an unconfirmed command with a fresh request ID.
