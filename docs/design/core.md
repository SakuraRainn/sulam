# Core library (`packages/core`)

English | [中文](core.zh.md)

Part of [DESIGN.md](../../DESIGN.md).

- Chain client: reading orders, products, split payouts.
- Shared types used by the web app and servers.
- Not used by the MVP check page: [sulam-check](check.md#dependencies) has its own small TypeScript reader, since this library is Rust.
- Later, for the checkout popup: Eravon's checks compiled to WebAssembly, if practical.
