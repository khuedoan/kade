# Privacy and stored data

## On this machine

| Data | Location on Linux and macOS |
| --- | --- |
| Desktop settings and restart rules | `$XDG_CONFIG_HOME/kade` |
| Saved machines and the default private device key, `peer.key` | `$XDG_DATA_HOME/kade` |
| Layout and recovery state, including program restart instructions | `$XDG_STATE_HOME/kade` |

See [File locations](configuration.md#file-locations) for default paths.
`KADE_IDENTITY_FILE` selects a different identity. Protect the private key and device grants
when you back up these directories. Do not include them in a bug report.

## On the network

A default publisher advertises a signed mapping from its public key to a relay.
Anyone with the key can look up that relay. A lookup can reveal the host key to the DNS resolver
and the public lookup service. Direct connections can reveal network addresses to the other peer.

To avoid public discovery, use `--direct-only` or a private `--relay-url`.
Give clients the explicit route and keep it with the host key.
See [Discovery and privacy](host-setup.md#discovery-and-privacy) before sharing the address.

## With a connected device

An authorized device has access to terminal output and can run commands.
A program can include sensitive data in a title, a path or a status message.
A host receives answers to its desktop prompts. Keep secrets out of these prompts.

Optional [interaction reports](desktop-control.md#report-desktop-interactions) tell a trusted host
about selection and clipboard actions. They exclude the selected text and clipboard contents.
Text you paste into a terminal still goes to the program running on the host.
