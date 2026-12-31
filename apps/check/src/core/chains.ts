// The chains sulam-check reads, with Eravon's facts for each.
//
// Sources (docs/design/check.md, docs/design/chains.md):
// - Eravon v0.1.7 crates/eravon-literals/src/constants.rs: STANDARD_TABLE,
//   FIRST_*, TRIAL_SEPOLIA, MULTICALL3, the networks' first blocks and tokens.
// - Eravon v0.1.7 crates/eravon-literals/src/factory.rs: the endpoints.
// - Eravon v0.1.7 base/eravon-standard/CODEHASH.md: the logic, the proxy
//   code hash, the board and its code hash.
// - Galeed lead, 2026-12-18: the Galeed registry and the succession book.

/** Which ABI an Eravon generation speaks. */
export type Shape = 'current' | 'trial';

/**
 * Which Eravon contract an order is on. New orders open on `current` only;
 * an order begun on an earlier one runs to its end there.
 */
export type Standard = 'current' | 'earlier' | 'trial';

export interface EravonRow {
  readonly standard: Standard;
  readonly logic: string;
  readonly proxyCodeHash: string;
  readonly shape: Shape;
}

export interface Token {
  readonly symbol: 'USDC' | 'USDT';
  readonly address: string;
  readonly decimals: number;
}

export interface Chain {
  /** The `--network` word of the installer (docs/design/chains.md). */
  readonly key: ChainKey;
  readonly id: number;
  readonly name: { readonly en: string; readonly zh: string };
  /** The prefix of Eravon's order number (constants.rs, ORDER_CHAINS). */
  readonly orderPrefix: string;
  /** The tokens G4 allows on this chain (docs/design/chains.md). */
  readonly tokens: readonly Token[];
  /** The chain's first Eravon block: the scan starts here without a hint. */
  readonly firstBlock: number;
  readonly eravon: readonly EravonRow[];
  readonly endpoints: readonly string[];
  /** Block explorer, for splits and recipients only, never for orders (D10). */
  readonly explorer: string;
}

export type ChainKey = 'base' | 'op-mainnet' | 'mainnet' | 'sepolia';

/** The current Eravon generation: the same logic on every chain (CREATE2). */
const CURRENT: EravonRow = {
  standard: 'current',
  logic: '0xAabe2B547b555d08c26ad09CEc4D9436bD5C2F80',
  proxyCodeHash: '0x231091139f91a9d0914d6e477cb7b93aaac3dc3bbffd0cf452fe6f1fd0cf5519',
  shape: 'current',
};

/** The one before Eravon 0.1.7 (constants.rs, first_on): the same ABI. */
const EARLIER: EravonRow = {
  standard: 'earlier',
  logic: '0x63c2C2a4b21Ad15d68F2A42e746feDB1D8470875',
  proxyCodeHash: '0x9fcd87aa6d3f7b07234d4eba0cd8277506802498b41c377764ef05b3afb5583f',
  shape: 'current',
};

/** Sepolia's past generation (constants.rs, TRIAL_SEPOLIA). */
const TRIAL_SEPOLIA: EravonRow = {
  standard: 'trial',
  logic: '0x092d6f5B8078441958cD165919041e3AeEA01Bca',
  proxyCodeHash: '0xabf13145f75f09139e0ff2b1ad9f379869ca80fa93451e22ea6dde467938ed47',
  shape: 'trial',
};

/** Eravon's board (CODEHASH.md): the same address on every chain. */
export const BOARD = '0x62D4040839c4d4b9480f0Fb60028b257acEf6420';
export const BOARD_CODE_HASH = '0xac601fba7fc2b8f38d9116c746dd485944f06d5306c4ed6930321b82b6035353';

export const MULTICALL3 = '0xcA11bde05977b3631167028862bE2a173976CA11';

// Not read in the MVP (docs/design/check.md#out-of-scope-for-the-mvp). Kept
// here for the later judge names (registry) and moved seller keys (book).
export const GALEED_REGISTRY = '0x5dA2894FC5260832330305f50F948401b3C904d8';
export const SUCCESSION_BOOK = '0x3db7c505dd25361f1a66f6c5bd96b48df27f668c';

/** Zikaron's registry on Ethereum mainnet (Zikaron v0.2.4 README.en.md, "Networks"). */
export const ZIKARON_REGISTRY = '0x36Ea8A857a5FE813429d4D9947000C644A88809A';
export const ZIKARON_FIRST_BLOCK = 26_087_229;

export const CHAINS: readonly Chain[] = [
  {
    key: 'base',
    id: 8453,
    name: { en: 'Base', zh: 'Base' },
    orderPrefix: 'Base',
    tokens: [
      { symbol: 'USDC', address: '0x833589fCD6eDb6E08f4c7C32D4f71b54bdA02913', decimals: 6 },
      { symbol: 'USDT', address: '0xfde4C96c8593536E31F229EA8f37b2ADa2699bb2', decimals: 6 },
    ],
    firstBlock: 70_877_371,
    eravon: [CURRENT, EARLIER],
    endpoints: ['https://mainnet.base.org', 'https://base.gateway.tenderly.co', 'https://base-rpc.publicnode.com'],
    explorer: 'basescan.org',
  },
  {
    key: 'op-mainnet',
    id: 10,
    name: { en: 'OP Mainnet', zh: 'OP Mainnet' },
    orderPrefix: 'OP',
    tokens: [
      { symbol: 'USDC', address: '0x0b2C639c533813f4Aa9D7837CAf62653d097Ff85', decimals: 6 },
      { symbol: 'USDT', address: '0x94b008aA00579c1307B0EF2c499aD98a8ce58e58', decimals: 6 },
    ],
    firstBlock: 159_372_716,
    eravon: [CURRENT, EARLIER],
    endpoints: ['https://mainnet.optimism.io', 'https://optimism.gateway.tenderly.co', 'https://optimism-rpc.publicnode.com'],
    explorer: 'optimistic.etherscan.io',
  },
  {
    key: 'mainnet',
    id: 1,
    name: { en: 'Ethereum mainnet', zh: '以太坊主网' },
    orderPrefix: 'Ethereum',
    tokens: [
      { symbol: 'USDC', address: '0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48', decimals: 6 },
      { symbol: 'USDT', address: '0xdAC17F958D2ee523a2206206994597C13D831ec7', decimals: 6 },
    ],
    firstBlock: 26_496_124,
    eravon: [CURRENT, EARLIER],
    endpoints: ['https://mainnet.gateway.tenderly.co', 'https://rpc.mevblocker.io', 'https://ethereum-rpc.publicnode.com'],
    explorer: 'etherscan.io',
  },
  {
    key: 'sepolia',
    id: 11_155_111,
    name: { en: 'Sepolia', zh: 'Sepolia' },
    orderPrefix: 'Sepolia',
    tokens: [
      { symbol: 'USDC', address: '0x1c7D4B196Cb0C7B01d743Fbc6116a902379C7238', decimals: 6 },
      { symbol: 'USDT', address: '0xaA8E23Fb1079EA71e0a56F48a2aA51851D8433D0', decimals: 6 },
    ],
    firstBlock: 11_998_635,
    eravon: [CURRENT, EARLIER, TRIAL_SEPOLIA],
    endpoints: [
      'https://rpc.sepolia.ethpandaops.io',
      'https://sepolia.gateway.tenderly.co',
      'https://ethereum-sepolia-rpc.publicnode.com',
    ],
    explorer: 'sepolia.etherscan.io',
  },
];

/** The chain the form starts on: Sepolia until a release for mainnet is
 * published, then 'base' (docs/design/check.md#naming-a-service). */
export const START_CHAIN: ChainKey = 'sepolia';

export function chainByKey(key: string): Chain | undefined {
  return CHAINS.find((c) => c.key === key);
}

export function chainById(id: number): Chain | undefined {
  return CHAINS.find((c) => c.id === id);
}

export function tokenOf(chain: Chain, address: string): Token | undefined {
  const a = address.toLowerCase();
  return chain.tokens.find((t) => t.address.toLowerCase() === a);
}

export function rowByCodeHash(chain: Chain, codeHash: string): EravonRow | undefined {
  const h = codeHash.toLowerCase();
  return chain.eravon.find((r) => r.proxyCodeHash.toLowerCase() === h);
}

export function rowByLogic(chain: Chain, logic: string): EravonRow | undefined {
  const l = logic.toLowerCase();
  return chain.eravon.find((r) => r.logic.toLowerCase() === l);
}

/** Eravon's order number: `<prefix> · 0x<8 hex>…<4 hex>` (constants.rs, order_number). */
export function orderNumber(chain: Chain, instance: string): string {
  const hex = instance.trim().replace(/^0x/i, '').toLowerCase();
  if (hex.length > 12) return `${chain.orderPrefix} · 0x${hex.slice(0, 8)}…${hex.slice(-4)}`;
  return `${chain.orderPrefix} · 0x${hex}`;
}
