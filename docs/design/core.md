# Core library (`packages/core`)

English | [中文](core.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- Used by the control server, sulam-node, the installer and the release tools.
- Shared types: the networks and tokens, and the messages of the [control ↔ node protocol](protocol.md).
- Ethereum building blocks: Keccak-256, addresses, ABI call data, RLP, and signing with the payout key ([sulam-split](split.md)). It reads no chain itself: orders and products are read through the `eravon` command line ([How Sulam uses Eravon](eravon.md)), and the few direct JSON-RPC reads are in the control server and the installer.
- Checks the installer and the control server share: the [judge check](eravon.md#judge-check) and the [payout address](split.md#payout-address), and the lock on the Eravon data root ([One writer per data root](eravon.md#one-writer-per-data-root)).
- What an `eravon` refusal says was done all the same, and cutting URLs to scheme and host before they are shown, since a path can hold an access token.
- Not used by the MVP check page: [sulam-check](check.md#dependencies) has its own small TypeScript reader, since this library is Rust.
- Later, for the checkout popup: Eravon's checks compiled to WebAssembly, if practical.
