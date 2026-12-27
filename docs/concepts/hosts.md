# Hosts and accounts

A host runs the shells for one workspace. The desktop can close and open again while
the host keeps the shells running. Stopping the host ends those processes.
[Recovery](recovery.md) starts new processes when possible.

A publisher gives authorized devices network access to that workspace.
It can stop accepting connections while the host continues to run.
A host public key identifies the destination. A device grant controls who can connect.

## Choose the account first

If you want the same shell on two laptops, [authorize both devices](../how-to/share-workspace.md)
for one account. Both devices can see and control the work in that account.

If two people need separate files, processes and grants, give each person a Linux account.
The [NixOS module](../how-to/linux-accounts.md) runs a host and a publisher under each account.
It requires an existing account for each entry. It does not create an account at first login.

A session groups work within a workspace. A new session does not isolate one user from another.
